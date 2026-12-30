//! Listening state for the built-in player (`docs/adr/playback.md`):
//! per-person progress (`edition_progress`), play sessions
//! (`playback_sessions`) and bookmarks (`bookmarks`).
//!
//! Progress is keyed `(user_id, edition_id)`: a position is a place on one
//! recording's timeline, so two recordings of one book each keep their
//! own. Reaching the end of any of them also sets the work's finished
//! flag (`user_title_state.is_finished`) in the same batch, which is what
//! the library page and Discover read. Listening also moves the work
//! through the person's shelves: a minute heard in one session puts it on
//! *reading* with the day they started, and finishing puts it on *read*
//! with the day they finished.
//!
//! A play session is one stretch of listening on one player. Its row is
//! also the leave to stream the edition's files
//! (`bookclerk_control_plane::authorize_playback` checks it afresh on every
//! request), and it stays as listening history once closed.
//!
//! Beside the position, `playback_furthest` keeps the furthest place the
//! person has heard ([`FurthestHeard`]), which is what other patrons are shown
//! (`store::patron_places`): going back does not lower it, and skipping
//! ahead does not raise it until a minute has been heard there.
//!
//! Every write is one atomic batch through the database plugin, never an
//! interactive transaction. The `playback` live topic moves when a session
//! opens or closes, an edition is finished, progress is set outright or a
//! bookmark changes; the position syncs of a playing session do not move
//! it, so open pages are not told to re-read every few seconds.

use std::collections::HashMap;

use bookclerk_plugin_abi::{DbType, DbValue, TypedDbStatement};
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder};

use super::listening_stats::{add_slots, heard_until};
use super::person_records::{person_change, person_change_if};
use super::personal_events::ChangeOrigin;
use super::personal_merge::CopyTimelineCut;
use super::user_title_state::local_day;
use super::{now_str, parse_dt, parse_dt_opt, LibraryStore};
use crate::entities::{
    bookmarks, edition_copies, edition_progress, editions, expressions, playback_furthest,
    playback_sessions,
};
use crate::error::{LibraryError, Result};
use crate::models::ReadingShelf;
use crate::store_support::{batch, bump, bump_if_any, read_paged, LiveTopic};
use bookclerk_node_proto::PersonKind;

/// The longest position or duration the player stores: sixty days, far
/// past any recording, and small enough that sums of two stay exact in
/// every database profile's integer.
pub const MAX_PLAYBACK_MS: u64 = 60 * 24 * 60 * 60 * 1000;

/// Most bookmarks one person keeps in one edition.
pub const MAX_BOOKMARKS_PER_EDITION: u64 = 200;

/// Longest bookmark title, in bytes (well inside the minimum database
/// profile's cell size).
pub const MAX_BOOKMARK_TITLE_BYTES: usize = 200;

/// Longest player name a session stores, in bytes.
pub const MAX_PLAYER_NAME_BYTES: usize = 64;

/// How close to the end, in milliseconds, counts as finished for a
/// recording longer than a minute.
const FINISHED_TAIL_MS: u64 = 30_000;

/// How long someone listens in one session, in milliseconds, before the
/// work counts as being read: long enough that opening a book to look at
/// it moves no shelf.
pub const READING_AFTER_MS: u64 = 60_000;

/// How much of a recording is heard on from a place someone skipped to, in
/// milliseconds, before it counts as the furthest place they have heard: a
/// look further on is not having heard the book up to there.
pub const HEARD_AFTER_SKIP_MS: u64 = 60_000;

/// How far a listener may get past where the listened time alone takes
/// them, in milliseconds and over a whole part heard, and still have gone on
/// without a jump: room for the skip buttons and for a report that arrives
/// late.
const RUN_SLACK_MS: i64 = 60_000;

/// The fastest a player plays, as recording time for each unit of time
/// listened.
const FASTEST_PLAY: u64 = 4;

/// A length of time on a recording's timeline, in milliseconds: a
/// position, a duration or time listened. At most [`MAX_PLAYBACK_MS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
pub struct PlaybackMs(u64);

impl PlaybackMs {
    /// The start of a recording.
    pub const ZERO: Self = Self(0);

    /// `ms` as a timeline length.
    ///
    /// # Returns
    ///
    /// `None` when `ms` is past [`MAX_PLAYBACK_MS`].
    #[must_use]
    pub fn new(ms: u64) -> Option<Self> {
        (ms <= MAX_PLAYBACK_MS).then_some(Self(ms))
    }

    /// The length in milliseconds.
    #[must_use]
    pub fn get(self) -> u64 {
        self.0
    }

    /// The stored integer. Always fits: the value is at most
    /// [`MAX_PLAYBACK_MS`].
    pub fn stored(self) -> i64 {
        i64::try_from(self.0).unwrap_or(i64::MAX)
    }

    /// The length a stored integer states, clamped into range (a negative
    /// or oversized cell reads as the nearest valid length).
    pub fn from_stored(stored: i64) -> Self {
        Self(u64::try_from(stored).unwrap_or(0).min(MAX_PLAYBACK_MS))
    }
}

/// True when `position` in a recording `duration` long counts as having
/// reached its end: within the last one percent, or within the last
/// thirty seconds of a recording longer than a minute.
///
/// # Arguments
///
/// * `position` - Where the listener is.
/// * `duration` - The recording's whole runtime; a zero duration is
///   unknown and never finished.
#[must_use]
pub fn reaches_end(position: PlaybackMs, duration: PlaybackMs) -> bool {
    let (position, duration) = (position.get(), duration.get());
    if duration == 0 {
        return false;
    }
    let last_percent = duration - duration / 100;
    let tail = duration > 60_000 && position.saturating_add(FINISHED_TAIL_MS) >= duration;
    position >= last_percent || tail
}

/// What kind of player opened a play session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PlayerKind {
    /// The web app in a browser.
    Web,
    /// The desktop window's native engine.
    Desktop,
    /// An outside player app, through the player API.
    App,
}

impl PlayerKind {
    /// Every kind, in stored order (the `playback_sessions.client_kind`
    /// CHECK list).
    pub const ALL: [Self; 3] = [Self::Web, Self::Desktop, Self::App];

    /// The stored spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Desktop => "desktop",
            Self::App => "app",
        }
    }

    /// The kind a stored spelling names; [`Self::App`] for an unknown one.
    #[must_use]
    pub fn parse(stored: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == stored)
            .unwrap_or(Self::App)
    }
}

/// A host event about how far a patron got in an edition, published after
/// the write it describes ([`LibraryStore::publish_progress_event`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressEvent {
    /// A session opened (`progress_started`).
    Started,
    /// A session closed, or progress was set outright
    /// (`progress_updated`). The position reports of a session that goes
    /// on publish nothing.
    Updated,
    /// The patron reached the end of an edition (`progress_finished`).
    Finished,
}

impl ProgressEvent {
    /// Every event, in the order of a read.
    pub const ALL: [Self; 3] = [Self::Started, Self::Updated, Self::Finished];

    /// The event type plugins subscribe to.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Started => crate::PROGRESS_STARTED,
            Self::Updated => crate::PROGRESS_UPDATED,
            Self::Finished => crate::PROGRESS_FINISHED,
        }
    }
}

/// How far one person has listened to one edition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionProgress {
    /// The listener (`users.id`).
    pub user_id: i64,
    /// The edition.
    pub edition_id: String,
    /// Where they are on the edition's timeline.
    pub position: PlaybackMs,
    /// The edition's runtime as the last player reported it.
    pub duration: Option<PlaybackMs>,
    /// True once they reached the end of this edition.
    pub is_finished: bool,
    /// When they first played it.
    pub started_at: DateTime<Utc>,
    /// When they last reached the end.
    pub finished_at: Option<DateTime<Utc>>,
    /// When the row last changed.
    pub updated_at: DateTime<Utc>,
    /// The language of the recording `position` was measured on
    /// (normalized, `en`); `None` when the files have one stream or the
    /// player chose none. Files with a stream per language have a timeline
    /// per language.
    pub language: Option<String>,
}

/// The furthest place one person has heard in one language of an edition.
///
/// It only rises: going back, or starting a finished edition over, leaves
/// it. Skipping ahead raises it once `HEARD_AFTER_SKIP_MS` of the
/// recording has been heard on from there, so what lies before it is what
/// the person knows of the book, or was content to skip.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FurthestHeard {
    /// The place, on the timeline of the copy it was measured on.
    pub position: PlaybackMs,
    /// The language of the recording it was measured on, as
    /// [`EditionProgress::language`] is for the position.
    pub language: Option<String>,
    /// What that copy leaves out of the store's timeline; `None` when
    /// unknown.
    pub cut: Option<CopyTimelineCut>,
}

impl FurthestHeard {
    /// The place on the timeline of a copy with another cut. It stays as it
    /// is when either cut is unknown.
    ///
    /// # Arguments
    ///
    /// * `to` - The other copy's cut.
    #[must_use]
    pub fn on_copy(&self, to: Option<CopyTimelineCut>) -> PlaybackMs {
        self.cut
            .zip(to)
            .and_then(|(from, to)| PlaybackMs::new(from.rebase(self.position.get(), to)))
            .unwrap_or(self.position)
    }
}

/// One stretch of listening on one player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackSession {
    /// Session id (hyphenated UUID).
    pub id: String,
    /// The listener (`users.id`).
    pub user_id: i64,
    /// The edition being played.
    pub edition_id: String,
    /// The node that opened the session and streams its files.
    pub serving_node_id: String,
    /// The destination the files are read from.
    pub destination: String,
    /// Digest of the edition's file rows when the session opened.
    pub files_digest: String,
    /// What kind of player opened it.
    pub client_kind: PlayerKind,
    /// The player's own name for itself.
    pub client_name: String,
    /// Where the session started from.
    pub start_position: PlaybackMs,
    /// Where it was at the last sync.
    pub position: PlaybackMs,
    /// Time spent listening in it, as the player counted.
    pub listened: PlaybackMs,
    /// When it opened.
    pub started_at: DateTime<Utc>,
    /// When it last synced.
    pub updated_at: DateTime<Utc>,
    /// When the player closed it; `None` while open.
    pub closed_at: Option<DateTime<Utc>>,
    /// The language it plays (normalized, `en`) when the edition's files
    /// hold a stream per language; `None` otherwise.
    pub language: Option<String>,
    /// How much of the store's timeline the copy it plays left out when it
    /// opened: its reports are positions on that copy. `None` when unknown.
    pub cut: Option<CopyTimelineCut>,
}

/// A place one person marked in one edition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    /// Bookmark id (hyphenated UUID).
    pub id: String,
    /// The person who made it (`users.id`).
    pub user_id: i64,
    /// The edition it is in.
    pub edition_id: String,
    /// The marked place, on `language`'s timeline.
    pub position: PlaybackMs,
    /// The language of the recording it was marked in (normalized, `en`);
    /// `None` when the edition's copy had no choice of languages.
    pub language: Option<String>,
    /// The person's note; may be empty.
    pub title: String,
    /// When it was made.
    pub created_at: DateTime<Utc>,
    /// When it last changed.
    pub updated_at: DateTime<Utc>,
}

/// Where a bookmark marks its edition: a place on one language's timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BookmarkPlace<'a> {
    /// The place.
    pub position: PlaybackMs,
    /// The language of the recording it is measured in (normalized, `en`);
    /// `None` when the edition's copy has no choice of languages.
    pub language: Option<&'a str>,
}

/// What the player needs to know of an edition before it plays
/// ([`LibraryStore::playback_edition`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackEdition {
    /// The edition.
    pub edition_id: String,
    /// The work it belongs to; `None` only while the edition is being
    /// moved between works.
    pub work_id: Option<String>,
    /// The edition's display title.
    pub title: String,
    /// Its runtime as the catalog states it, to the minute; players
    /// report the exact one once they have loaded the audio.
    pub runtime: Option<PlaybackMs>,
    /// The language of its expression, normalized (`en`); `None` when the
    /// catalog does not say or the code is not one the library knows.
    pub language: Option<String>,
}

/// The one of an edition's copies a player plays, whose timeline its
/// positions are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayedCopy<'a> {
    /// The destination the files are read from.
    pub destination: &'a str,
    /// The key of the first file played, which tells the copies on one
    /// destination apart; `None` when it isn't known, for the first copy
    /// stored there.
    pub key: Option<&'a str>,
}

/// A play session to open ([`LibraryStore::open_playback_session`]).
#[derive(Debug, Clone, Copy)]
pub struct NewPlaybackSession<'a> {
    /// The listener (`users.id`).
    pub user_id: i64,
    /// The edition to play.
    pub edition_id: &'a str,
    /// This node's id: it streams the files.
    pub serving_node_id: &'a str,
    /// The copy whose files will be read.
    pub played: PlayedCopy<'a>,
    /// Digest of the edition's file rows on that destination
    /// (`bookclerk_control_plane::PlaybackPlan::digest`).
    pub files_digest: &'a str,
    /// What kind of player asks.
    pub client_kind: PlayerKind,
    /// The player's own name; at most [`MAX_PLAYER_NAME_BYTES`] bytes are
    /// kept.
    pub client_name: &'a str,
    /// The language the session plays (normalized, `en`) when the files
    /// hold a stream per language; `None` otherwise. Its reports record
    /// it as the language of the person's position.
    pub language: Option<&'a str>,
    /// The language of the stream a player that picks none hears (the
    /// first file's default stream), when `language` is set and that
    /// stream names one. A stored position with no language was measured
    /// on that stream, so the open labels such a position with it: a
    /// session in another language then cannot take it over unheard.
    pub default_language: Option<&'a str>,
    /// Where to start instead of the stored position: the stored position
    /// mapped from another language's timeline, or the start when it
    /// could not be. `None` starts from the stored position, or from the
    /// start of a finished edition or of a position the row records in
    /// another language than `language` (one a report stored after the
    /// caller read the row). The stored position is left as it is until
    /// the session's first report.
    pub start: Option<PlaybackMs>,
}

/// What a player reports about a playing session
/// ([`LibraryStore::sync_playback_session`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackSync {
    /// Where the listener is now.
    pub position: PlaybackMs,
    /// Time listened since the last sync of this session.
    pub listened: PlaybackMs,
    /// The recording's whole runtime, when the player knows it.
    pub duration: Option<PlaybackMs>,
    /// True when this is the session's last report: it closes.
    pub close: bool,
}

/// The result of a sync or of setting progress outright.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackChange {
    /// The person's progress after the write.
    pub progress: EditionProgress,
    /// True when this write is the one that reached the edition's end.
    pub became_finished: bool,
}

/// Progress to set outright ([`LibraryStore::set_edition_progress`]): a
/// seek from a page with no session, Mark finished, or Start over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditionProgressEdit {
    /// The position to store; `None` keeps it.
    pub position: Option<PlaybackMs>,
    /// The runtime to store; `None` keeps it.
    pub duration: Option<PlaybackMs>,
    /// `Some(true)` marks the edition (and its work) finished,
    /// `Some(false)` clears the edition's flag only, `None` decides from
    /// the position and runtime.
    pub finished: Option<bool>,
}

/// A page position of [`LibraryStore::list_edition_progress`]: the last
/// row of the page before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressCursor {
    /// That row's `updated_at`, as stored.
    pub updated_at: String,
    /// That row's edition.
    pub edition_id: String,
}

/// Maps a stored furthest place.
pub(super) fn map_furthest(m: playback_furthest::Model) -> FurthestHeard {
    FurthestHeard {
        position: PlaybackMs::from_stored(m.furthest_ms),
        language: Some(m.language).filter(|code| !code.is_empty()),
        cut: CopyTimelineCut::from_stored(m.lead_in_cut_ms, m.tail_cut_ms),
    }
}

/// Maps a stored progress row.
fn map_progress(m: edition_progress::Model) -> EditionProgress {
    EditionProgress {
        user_id: m.user_id,
        edition_id: m.edition_id,
        position: PlaybackMs::from_stored(m.position_ms),
        duration: m.duration_ms.map(PlaybackMs::from_stored),
        is_finished: m.is_finished != 0,
        started_at: parse_dt(&m.started_at),
        finished_at: parse_dt_opt(m.finished_at.as_deref()),
        updated_at: parse_dt(&m.updated_at),
        language: Some(m.language).filter(|code| !code.is_empty()),
    }
}

/// Maps a stored session row.
pub(super) fn map_session(m: playback_sessions::Model) -> PlaybackSession {
    PlaybackSession {
        id: m.id,
        user_id: m.user_id,
        edition_id: m.edition_id,
        serving_node_id: m.serving_node_id,
        destination: m.destination,
        files_digest: m.files_digest,
        client_kind: PlayerKind::parse(&m.client_kind),
        client_name: m.client_name,
        start_position: PlaybackMs::from_stored(m.start_position_ms),
        position: PlaybackMs::from_stored(m.position_ms),
        listened: PlaybackMs::from_stored(m.listened_ms),
        started_at: parse_dt(&m.started_at),
        updated_at: parse_dt(&m.updated_at),
        closed_at: parse_dt_opt(m.closed_at.as_deref()),
        language: Some(m.language).filter(|code| !code.is_empty()),
        cut: CopyTimelineCut::from_stored(m.lead_in_cut_ms, m.tail_cut_ms),
    }
}

/// Maps a stored bookmark row.
pub(super) fn map_bookmark(m: bookmarks::Model) -> Bookmark {
    Bookmark {
        id: m.id,
        user_id: m.user_id,
        edition_id: m.edition_id,
        position: PlaybackMs::from_stored(m.position_ms),
        language: Some(m.language).filter(|language| !language.is_empty()),
        title: m.title,
        created_at: parse_dt(&m.created_at),
        updated_at: parse_dt(&m.updated_at),
    }
}

/// `text` cut to at most `max` bytes on a character boundary.
pub fn truncated(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The condition, for a statement later in a sync's batch, that the
/// batch's own session update took effect: the session row carries the
/// batch's timestamp. Binds the session id, then that timestamp.
const SESSION_MOVED: &str =
    "EXISTS (SELECT 1 FROM playback_sessions WHERE id = ? AND updated_at = ?)";

/// How many quarter hours of listening a report writes in its own batch.
const SLOTS_IN_REPORT: usize = 2;

/// [`READING_AFTER_MS`] as a length.
const READING_AFTER: PlaybackMs = PlaybackMs(READING_AFTER_MS);

/// The condition, for a statement later in a sync's batch, that the
/// batch's own session update took the session past [`READING_AFTER_MS`]
/// of listening. Binds the session id, the batch's timestamp, the mark,
/// the time the report added and the mark again.
const HEARD_ENOUGH_HERE: &str = "EXISTS (SELECT 1 FROM playback_sessions \
     WHERE id = ? AND updated_at = ? AND listened_ms >= ? AND listened_ms - ? < ?)";

/// The statements that store one person's position in one edition,
/// without the change markers a local write adds (see
/// [`progress_statements`]).
pub(crate) struct ProgressStatements {
    /// The statements, in order.
    pub(crate) statements: Vec<TypedDbStatement>,
    /// Index of the read that answers whether the edit finished the
    /// edition.
    pub(crate) probe: usize,
    /// Index of the Library browse bump, for
    /// [`LibraryStore::record_browse_change`].
    pub(crate) browse: usize,
}

/// Scalar SQL for one column (`lead_in_cut_ms` or `tail_cut_ms`) of the cut
/// of an edition's stored copy, when some stored copy's is known: the first
/// one's, by destination id and then by copy. Binds the edition.
fn edition_cut_sql(column: &str) -> String {
    format!(
        "(SELECT {column} FROM edition_copies \
         WHERE edition_id = ? AND state = 'stored' AND lead_in_cut_ms IS NOT NULL \
         ORDER BY destination, copy_format, copy_quality, copy_language LIMIT 1)"
    )
}

/// The copy a position an edit carries was measured on
/// ([`progress_statements`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PositionCut {
    /// The copy the row's position already was, or the edition's stored
    /// copy when the row has no position yet.
    AsStored,
    /// A copy with this cut; `None` for one whose cut is unknown.
    Of(Option<CopyTimelineCut>),
}

/// How [`progress_statements`] stores an edit: when, and what it knows of
/// where the edit came from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ProgressWrite<'a> {
    /// The batch's timestamp.
    pub(crate) now: &'a str,
    /// When the edit's position changed; `None` for `now`.
    pub(crate) position_at: Option<&'a str>,
    /// The copy the position was measured on.
    pub(crate) cut: PositionCut,
    /// What the edit is, which decides whether a finish gets a day.
    pub(crate) by: FinishedBy,
}

/// Which copy of the edition a position given to
/// [`LibraryStore::store_edition_progress`] was measured on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionCopy<'a> {
    /// The copy the stored position was measured on.
    AsStored,
    /// This copy, the one a player here plays.
    On(PlayedCopy<'a>),
    /// A copy nobody can name, such as one played here while the
    /// destinations could not be read.
    Unknown,
}

/// Listening done in a session the library did not see, such as one an app
/// played offline and uploaded afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfflineListening {
    /// When it ended; a time ahead of this server's clock counts as now.
    pub at: DateTime<Utc>,
    /// Time heard in the session.
    pub listened: PlaybackMs,
    /// Who told the library of it: the patron for a player's own upload, an
    /// import for a history brought in. The events it publishes say so, and
    /// only a patron's go on to their stores.
    pub origin: ChangeOrigin<'static>,
}

/// Whose positions [`rebase_progress`] moves.
#[derive(Debug, Clone, Copy)]
pub(crate) enum RebasedPositions<'a> {
    /// One listener's, whichever copy it was measured on: they play the
    /// copy it moves to.
    Listener(i64),
    /// Every listener's with the cut this one of the edition's copies is
    /// recorded with, before a write changes it. A position does not name
    /// its copy, so none moves while another stored copy has that cut
    /// too: a listener on that one keeps their place, and one who plays the
    /// new copy moves then.
    MeasuredOn {
        /// The destination whose copy is about to change.
        destination: &'a str,
        /// Which of the edition's copies there.
        label: &'a super::edition_copies::CopyLabel,
        /// The version of that copy the write was planned from
        /// (`edition_copies.write_id`): nothing moves once another write
        /// replaced it. `None` for a write that applies to any version.
        write_id: Option<&'a str>,
    },
}

/// The statement that moves positions measured on a copy of `edition_id`
/// with another cut onto the timeline of a copy with `cut`: by the
/// difference in lead-in, and no further than that copy's end when a player
/// reported the other copy's runtime ([`CopyTimelineCut::rebase_within`]).
/// The reported runtime is dropped with the move. A position whose copy's
/// cut is unknown stays as it is.
///
/// The change times stay: the listener did not move, and store sync's
/// last-writer-wins order goes by them.
///
/// # Arguments
///
/// * `edition_id` - The edition.
/// * `whose` - The positions to move.
/// * `cut` - The cut of the copy to move the positions to.
pub(crate) fn rebase_progress(
    edition_id: &str,
    whose: RebasedPositions<'_>,
    cut: CopyTimelineCut,
) -> TypedDbStatement {
    let (condition, condition_binds) = other_cut_condition(edition_id, whose, cut);
    let (lead_in, tail) = CopyTimelineCut::to_stored(Some(cut));
    let both = lead_in.zip(tail).map(|(a, b)| a.saturating_add(b));
    let mut binds = vec![
        batch::int_opt(lead_in),
        batch::int_opt(tail),
        batch::int_opt(both),
        batch::int_opt(both),
        batch::int_opt(lead_in),
        batch::int_opt(lead_in),
        batch::int_opt(tail),
    ];
    binds.extend(condition_binds);
    batch::exec(
        &format!(
            // Every column is read as it was before the statement. The
            // branches: the start (also of a position inside the intro this
            // copy cuts), past this copy's end, and the plain move.
            "UPDATE edition_progress SET position_ms = CASE \
             WHEN position_ms = 0 OR position_ms + lead_in_cut_ms <= ? THEN 0 \
             WHEN duration_ms IS NOT NULL \
             AND position_ms + ? > duration_ms + COALESCE(tail_cut_ms, 0) \
             THEN CASE WHEN duration_ms + lead_in_cut_ms + COALESCE(tail_cut_ms, 0) > ? \
             THEN duration_ms + lead_in_cut_ms + COALESCE(tail_cut_ms, 0) - ? ELSE 0 END \
             ELSE position_ms + lead_in_cut_ms - ? END, \
             duration_ms = NULL, lead_in_cut_ms = ?, tail_cut_ms = ? \
             WHERE {condition}"
        ),
        binds,
    )
}

/// The query for whether [`rebase_progress`] with the same arguments would
/// move a position.
pub(crate) fn rebase_probe(
    edition_id: &str,
    whose: RebasedPositions<'_>,
    cut: CopyTimelineCut,
) -> TypedDbStatement {
    let (condition, binds) = other_cut_condition(edition_id, whose, cut);
    batch::query(
        &format!("SELECT 1 FROM edition_progress WHERE {condition}"),
        binds,
        1,
    )
}

/// The `edition_progress` condition for the rows [`rebase_progress`]
/// moves, with its binds.
fn other_cut_condition(
    edition_id: &str,
    whose: RebasedPositions<'_>,
    cut: CopyTimelineCut,
) -> (String, Vec<DbValue>) {
    let (lead_in, tail) = CopyTimelineCut::to_stored(Some(cut));
    let mut sql = String::from(
        "edition_id = ? AND lead_in_cut_ms IS NOT NULL \
         AND (lead_in_cut_ms <> ? OR tail_cut_ms <> ?)",
    );
    let mut binds = vec![
        batch::text(edition_id),
        batch::int_opt(lead_in),
        batch::int_opt(tail),
    ];
    match whose {
        RebasedPositions::Listener(user_id) => {
            sql.push_str(" AND user_id = ?");
            binds.push(batch::int(user_id));
        }
        RebasedPositions::MeasuredOn {
            destination,
            label,
            write_id,
        } => {
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM edition_copies c WHERE c.edition_id = ? \
                 AND c.destination = ? AND c.copy_format = ? AND c.copy_quality = ? \
                 AND c.copy_language = ? AND c.lead_in_cut_ms = edition_progress.lead_in_cut_ms \
                 AND c.tail_cut_ms = edition_progress.tail_cut_ms) \
                 AND NOT EXISTS (SELECT 1 FROM edition_copies o WHERE o.edition_id = ? \
                 AND NOT (o.destination = ? AND o.copy_format = ? AND o.copy_quality = ? \
                 AND o.copy_language = ?) AND o.state = 'stored' \
                 AND o.lead_in_cut_ms = edition_progress.lead_in_cut_ms \
                 AND o.tail_cut_ms = edition_progress.tail_cut_ms)",
            );
            let copy = super::edition_copies::copy_row_binds(edition_id, destination, label);
            binds.extend(copy.iter().cloned());
            binds.extend(copy.iter().cloned());
            if let Some(write_id) = write_id {
                sql.push_str(
                    " AND EXISTS (SELECT 1 FROM edition_copies w WHERE w.edition_id = ? \
                     AND w.destination = ? AND w.copy_format = ? AND w.copy_quality = ? \
                     AND w.copy_language = ? AND w.state = 'stored' AND w.write_id = ?)",
                );
                binds.extend(copy);
                binds.push(batch::text(write_id));
            }
        }
    }
    (sql, binds)
}

/// The statements that store `edit` as one person's position in one
/// edition, without change markers: a local write adds its own, and a
/// record that came over a link adds none (the sender's records carry the
/// change, and its own title-state record the finish).
///
/// Whether the edit finishes the edition is decided by the update from
/// the row as it finds it, not from an earlier read: a field the edit
/// leaves out is the row's, and an edit that leaves the finished flag out
/// finishes the edition when the row was finished or the position (the
/// edit's, else the row's) reaches the end of the runtime (the edit's,
/// else the row's).
///
/// A position the edit carries is dated `position_at` when given (the
/// store's change time for a position the store sync pulled), else `now`.
/// `by` says what the edit is, which decides whether a finish gets a day.
/// `cut` says which copy it was measured on. An edit without a position, or
/// with the row's own position on a copy whose cut is unknown, leaves the
/// row's cut. A position that moves the row to another cut drops the
/// row's runtime, which was the other copy's, unless the edit has its own.
pub(crate) fn progress_statements(
    user_id: i64,
    edition_id: &str,
    work_id: Option<&str>,
    edit: &EditionProgressEdit,
    write: ProgressWrite<'_>,
) -> ProgressStatements {
    let ProgressWrite {
        now,
        position_at,
        cut,
        by,
    } = write;
    let duration = match (edit.position, cut) {
        (None, _) | (_, PositionCut::AsStored) => {
            SqlOperand::bound_or(edit.duration, "duration_ms")
        }
        (Some(_), PositionCut::Of(Some(cut))) => {
            SqlOperand::runtime_or(edit.duration, on_cut_sql(Some(cut)))
        }
        // The row's own position keeps the row's cut, so its runtime too.
        (Some(position), PositionCut::Of(None)) => {
            let (condition, mut binds) = on_cut_sql(None);
            binds.push(batch::int(position.stored()));
            SqlOperand::runtime_or(
                edit.duration,
                (format!("{condition} OR position_ms = ?"), binds),
            )
        }
    };
    let (reaches, reaches_binds) = reaches_end_sql(
        &SqlOperand::bound_or(edit.position, "position_ms"),
        &duration,
    );
    let finished_sql =
        format!("COALESCE(?, CASE WHEN is_finished = 1 OR {reaches} THEN 1 ELSE 0 END)");
    let finished_binds = || {
        let mut binds = vec![batch::int_opt(edit.finished.map(i64::from))];
        binds.extend(reaches_binds.iter().cloned());
        binds
    };
    let duration_sql = &duration.sql;
    let mut update_binds = vec![ms_opt(edit.position)];
    update_binds.extend(duration.binds.iter().cloned());
    update_binds.extend(finished_binds());
    update_binds.extend(finished_binds());
    update_binds.extend([
        batch::text(now),
        batch::text_opt(edit.position.map(|_| position_at.unwrap_or(now))),
        batch::text(now),
    ]);
    // Only a position is measured on a copy.
    let mut cut_sql = String::new();
    if let Some(position) = edit.position {
        let known = match cut {
            PositionCut::Of(Some(cut)) => CopyTimelineCut::to_stored(Some(cut)),
            PositionCut::Of(None) | PositionCut::AsStored => (None, None),
        };
        for (column, stored) in [("lead_in_cut_ms", known.0), ("tail_cut_ms", known.1)] {
            let value = match cut {
                PositionCut::Of(Some(_)) => {
                    update_binds.push(batch::int_opt(stored));
                    "?".to_owned()
                }
                PositionCut::Of(None) => {
                    update_binds.push(batch::int(position.stored()));
                    format!("CASE WHEN position_ms = ? THEN {column} END")
                }
                PositionCut::AsStored => {
                    update_binds.push(batch::text(edition_id));
                    format!(
                        "COALESCE({column}, CASE WHEN position_ms = 0 THEN {} END)",
                        edition_cut_sql(column)
                    )
                }
            };
            cut_sql.push_str(&format!(", {column} = {value}"));
        }
    }
    update_binds.extend([
        batch::int(user_id),
        batch::text(edition_id),
    ]);
    let mut statements = vec![
        batch::exec(
            "INSERT OR IGNORE INTO edition_progress \
             (user_id, edition_id, position_ms, is_finished, started_at, updated_at) \
             VALUES (?, ?, 0, 0, ?, ?)",
            vec![
                batch::int(user_id),
                batch::text(edition_id),
                batch::text(now),
                batch::text(now),
            ],
        ),
        batch::exec(
            // Every `SET` expression reads the row as it was before this
            // statement, so `finished_at` is stamped exactly on the
            // unfinished-to-finished transition.
            &format!(
                "UPDATE edition_progress SET position_ms = COALESCE(?, position_ms), \
                 duration_ms = {duration_sql}, \
                 is_finished = {finished_sql}, \
                 finished_at = CASE WHEN is_finished = 0 AND {finished_sql} = 1 \
                 THEN ? ELSE finished_at END, \
                 position_changed_at = COALESCE(?, position_changed_at), updated_at = ?{cut_sql} \
                 WHERE user_id = ? AND edition_id = ?"
            ),
            update_binds,
        ),
    ];
    if let Some(work_id) = work_id {
        statements.extend(work_finished(
            user_id,
            work_id,
            edition_id,
            now,
            by,
        ));
        statements.extend(finish_is_taste_evidence(user_id, edition_id, now));
    }
    let probe = statements.len();
    statements.push(finished_here_probe(user_id, edition_id, now));
    // A finish changes which Library pages list the work.
    let browse = statements.len();
    if work_id.is_some() {
        statements.extend(super::library_index::browse_bump(Some(
            finished_here_probe(user_id, edition_id, now),
        )));
    }
    statements.push(bump(LiveTopic::Playback));
    ProgressStatements {
        statements,
        probe,
        browse,
    }
}

/// The statement that records the language of the recording a stored
/// position was measured on, for a position that came from another library;
/// a `language` of `None` clears it. Run after [`progress_statements`],
/// which keeps the row's language.
pub(crate) fn progress_language_statement(
    user_id: i64,
    edition_id: &str,
    language: Option<&str>,
) -> TypedDbStatement {
    batch::exec(
        "UPDATE edition_progress SET language = ? WHERE user_id = ? AND edition_id = ?",
        vec![
            batch::text(language.unwrap_or_default()),
            batch::int(user_id),
            batch::text(edition_id),
        ],
    )
}

/// A place somebody has heard up to, to raise their furthest one to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeardPlace<'a> {
    /// The listener (`users.id`).
    pub user_id: i64,
    /// The edition.
    pub edition_id: &'a str,
    /// The language it was measured in; `None` as in
    /// [`EditionProgress::language`].
    pub language: Option<&'a str>,
    /// The place.
    pub position: PlaybackMs,
    /// The cut of the copy it was measured on, when known.
    pub cut: Option<CopyTimelineCut>,
}

impl HeardPlace<'_> {
    /// The place on the store's timeline, the one two copies with different
    /// cuts compare on. An unknown cut counts as none.
    fn uncut(&self) -> i64 {
        let lead_in = CopyTimelineCut::to_stored(self.cut).0.unwrap_or(0);
        self.position.stored().saturating_add(lead_in)
    }

    /// The furthest place stored for the same listener, edition and
    /// language, on the store's timeline, as an SQL operand that is `NULL`
    /// when there is none.
    fn stored_furthest(&self) -> SqlOperand {
        SqlOperand {
            sql: "(SELECT f.furthest_ms + COALESCE(f.lead_in_cut_ms, 0) \
                  FROM playback_furthest f WHERE f.user_id = ? AND f.edition_id = ? \
                  AND f.language = ?)"
                .to_owned(),
            binds: vec![
                batch::int(self.user_id),
                batch::text(self.edition_id),
                batch::text(self.language.unwrap_or_default()),
            ],
        }
    }

    /// The statements that raise the furthest place heard to this one, for
    /// a place known to have been listened up to: the store's own, or one
    /// another library counts as heard.
    pub(crate) fn raise(&self, now: &str) -> [TypedDbStatement; 2] {
        self.raise_if(now, "1 = 1", &[])
    }

    /// [`Self::raise`] for a session an app played without the library:
    /// only when enough was heard ([`HEARD_AFTER_SKIP_MS`]) and that
    /// listening could have led here from what they had already heard. An
    /// offline session does not say where it skipped.
    ///
    /// # Arguments
    ///
    /// * `listened` - The time heard in the session.
    /// * `now` - The batch's timestamp.
    fn raise_offline(&self, listened: PlaybackMs, now: &str) -> Vec<TypedDbStatement> {
        if listened.get() < HEARD_AFTER_SKIP_MS {
            return Vec::new();
        }
        let furthest = self.stored_furthest();
        let mut binds = vec![batch::int(self.uncut())];
        binds.extend(furthest.binds);
        binds.push(batch::int(play_reach(listened).saturating_add(RUN_SLACK_MS)));
        self.raise_if(now, &format!("? <= COALESCE({}, 0) + ?", furthest.sql), &binds)
            .into()
    }

    /// [`Self::raise`] for a session's report, run after the statement that
    /// stores the report in the session's row: only for a part heard
    /// without a jump that began at the start or at a place already heard,
    /// or of which [`HEARD_AFTER_SKIP_MS`] has been heard.
    ///
    /// # Arguments
    ///
    /// * `session_id` - The session.
    /// * `now` - The batch's timestamp, which the session's row carries
    ///   once the report is stored.
    fn raise_in_session(&self, session_id: &str, now: &str) -> [TypedDbStatement; 2] {
        let furthest = self.stored_furthest();
        let lead_in = CopyTimelineCut::to_stored(self.cut).0.unwrap_or(0);
        let mut binds = vec![
            batch::text(session_id),
            batch::text(now),
            batch::int(PlaybackMs(HEARD_AFTER_SKIP_MS).stored()),
            batch::int(self.position.stored()),
            batch::int(lead_in),
        ];
        binds.extend(furthest.binds);
        let condition = format!(
            "EXISTS (SELECT 1 FROM playback_sessions s \
             WHERE s.id = ? AND s.updated_at = ? AND s.listened_ms > 0 \
             AND (s.run_from_ms = 0 OR s.run_from_ms + s.run_skipped_ms + ? <= ? \
             OR s.run_from_ms + ? <= {}))",
            furthest.sql
        );
        self.raise_if(now, &condition, &binds)
    }

    /// The `INSERT OR IGNORE` and the `UPDATE` that store this place when
    /// it is further than the stored one and `condition` holds.
    ///
    /// # Arguments
    ///
    /// * `now` - The batch's timestamp.
    /// * `condition` - An SQL condition both statements also need, naming no
    ///   column of the outer statement.
    /// * `params` - The condition's binds.
    fn raise_if(&self, now: &str, condition: &str, params: &[DbValue]) -> [TypedDbStatement; 2] {
        let (lead_in, tail) = CopyTimelineCut::to_stored(self.cut);
        let language = self.language.unwrap_or_default();
        let mut insert = vec![
            batch::int(self.user_id),
            batch::text(self.edition_id),
            batch::text(language),
            batch::int(self.position.stored()),
            batch::int_opt(lead_in),
            batch::int_opt(tail),
            batch::text(now),
        ];
        insert.extend(params.iter().cloned());
        let mut update = vec![
            batch::int(self.position.stored()),
            batch::int_opt(lead_in),
            batch::int_opt(tail),
            batch::text(now),
            batch::int(self.user_id),
            batch::text(self.edition_id),
            batch::text(language),
            batch::int(self.uncut()),
        ];
        update.extend(params.iter().cloned());
        [
            batch::exec(
                &format!(
                    "INSERT OR IGNORE INTO playback_furthest \
                     (user_id, edition_id, language, furthest_ms, lead_in_cut_ms, tail_cut_ms, \
                      updated_at) SELECT ?, ?, ?, ?, ?, ?, ? WHERE {condition}"
                ),
                insert,
            ),
            batch::exec(
                &format!(
                    "UPDATE playback_furthest SET furthest_ms = ?, lead_in_cut_ms = ?, \
                     tail_cut_ms = ?, updated_at = ? \
                     WHERE user_id = ? AND edition_id = ? AND language = ? \
                     AND furthest_ms + COALESCE(lead_in_cut_ms, 0) < ? AND {condition}"
                ),
                update,
            ),
        ]
    }
}

/// The statements that forget one person's progress in one edition,
/// without change markers. The work's finished flag is left as it is.
/// Statement 0 is the delete.
pub(crate) fn progress_delete_statements(user_id: i64, edition_id: &str) -> Vec<TypedDbStatement> {
    vec![
        batch::exec(
            "DELETE FROM edition_progress WHERE user_id = ? AND edition_id = ?",
            vec![batch::int(user_id), batch::text(edition_id)],
        ),
        batch::exec(
            "DELETE FROM playback_furthest WHERE user_id = ? AND edition_id = ?",
            vec![batch::int(user_id), batch::text(edition_id)],
        ),
        bump(LiveTopic::Playback),
    ]
}

/// The statements that remove one of a person's bookmarks, without change
/// markers. Statement 0 is the delete.
pub(crate) fn bookmark_delete_statements(user_id: i64, id: &str) -> Vec<TypedDbStatement> {
    vec![
        batch::exec(
            "DELETE FROM bookmarks WHERE id = ? AND user_id = ?",
            vec![batch::text(id), batch::int(user_id)],
        ),
        bump(LiveTopic::Playback),
    ]
}

/// The two statements that put a work on the reading shelf for one person
/// who listened to it, with `started_on` as the day they started:
/// `UPDATE`, then `INSERT OR IGNORE` guarded on the work existing.
///
/// Only a work on no shelf, *want to read* or *did not finish* moves. A
/// finished work, or one on *read*, stays: playing it again is not a first
/// reading. A start day already there is kept.
///
/// # Arguments
///
/// * `user_id` - The person.
/// * `work_id` - The work.
/// * `started_on` - The day they started, `YYYY-MM-DD`.
/// * `now` - The batch's timestamp.
/// * `condition` - An SQL condition both statements also need.
/// * `params` - The condition's binds.
fn work_reading(
    user_id: i64,
    work_id: &str,
    started_on: &str,
    now: &str,
    condition: &str,
    params: &[DbValue],
) -> [TypedDbStatement; 2] {
    let reading = ReadingShelf::Reading.as_str();
    let mut update = vec![
        batch::text(reading),
        batch::text(now),
        batch::text(now),
        batch::text(started_on),
        batch::text(now),
        batch::int(user_id),
        batch::text(work_id),
        batch::text(ReadingShelf::WantToRead.as_str()),
        batch::text(ReadingShelf::DidNotFinish.as_str()),
    ];
    update.extend(params.iter().cloned());
    let mut insert = vec![
        batch::int(user_id),
        batch::text(work_id),
        batch::text(reading),
        batch::text(now),
        batch::text(started_on),
        batch::text(now),
        batch::text(now),
        batch::text(work_id),
    ];
    insert.extend(params.iter().cloned());
    [
        batch::exec(
            &format!(
                "UPDATE user_title_state SET reading_status = ?, reading_status_changed_at = ?, \
                 reading_dates_changed_at = CASE WHEN started_on IS NULL \
                 THEN ? ELSE reading_dates_changed_at END, \
                 started_on = COALESCE(started_on, ?), updated_at = ? \
                 WHERE user_id = ? AND work_id = ? AND is_finished = 0 \
                 AND (reading_status IS NULL OR reading_status = ? OR reading_status = ?) \
                 AND {condition}"
            ),
            update,
        ),
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO user_title_state \
                 (user_id, work_id, is_finished, reading_status, reading_status_changed_at, \
                 started_on, reading_dates_changed_at, updated_at) \
                 SELECT ?, ?, 0, ?, ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM works WHERE id = ?) \
                 AND {condition}"
            ),
            insert,
        ),
    ]
}

/// The statements that put a work on the reading shelf for `heard`
/// ([`work_reading`]), dated by when it was played, unless the person changed
/// the shelf after that: their choice is the newer one. None when less than
/// [`READING_AFTER_MS`] was heard.
fn offline_reading(
    user_id: i64,
    work_id: &str,
    heard: OfflineListening,
    now: &str,
) -> Vec<TypedDbStatement> {
    if heard.listened < READING_AFTER {
        return Vec::new();
    }
    let at = heard.at.min(parse_dt(now));
    work_reading(
        user_id,
        work_id,
        &local_day(at),
        now,
        "NOT EXISTS (SELECT 1 FROM user_title_state \
         WHERE user_id = ? AND work_id = ? AND reading_status_changed_at > ?)",
        &[
            batch::int(user_id),
            batch::text(work_id),
            batch::text(&at.to_rfc3339()),
        ],
    )
    .to_vec()
}

/// What finished an edition, which decides whether the day is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FinishedBy {
    /// Listening reached the end, at this time: the person finished it on
    /// that day.
    Listening(DateTime<Utc>),
    /// Progress was set outright, such as Mark finished: today is the day
    /// only for a work on the reading shelf. One marked without having
    /// been listened to here may have been read years ago.
    Edit,
}

/// The two statements that set a work's finished flag for one person and
/// put it on the read shelf, as finishing it in the editor does, keeping
/// their ratings and tags: `UPDATE`, then `INSERT OR IGNORE` guarded on
/// the work existing. The shelf's change time moves only when the shelf
/// does. The day they finished is stored when `by` says it is known and
/// no day is there yet.
///
/// Both run only when the same batch finished the edition: its progress
/// update stamped `finished_at` with the batch's timestamp
/// ([`FINISHED_HERE`]). The decision is the row's as the batch found it,
/// so a report that lost a race with another one, or with the session's
/// close, does not finish the work.
///
/// # Arguments
///
/// * `user_id` - The person.
/// * `work_id` - The work.
/// * `edition_id` - The edition whose progress row decides.
/// * `now` - The batch's timestamp.
/// * `by` - What finished it.
fn work_finished(
    user_id: i64,
    work_id: &str,
    edition_id: &str,
    now: &str,
    by: FinishedBy,
) -> [TypedDbStatement; 2] {
    let mark = || {
        vec![
            batch::int(user_id),
            batch::text(edition_id),
            batch::text(now),
        ]
    };
    let read = ReadingShelf::Read.as_str();
    let reading = ReadingShelf::Reading.as_str();
    let (listened, at) = match by {
        FinishedBy::Listening(at) => (true, at),
        FinishedBy::Edit => (false, parse_dt(now)),
    };
    let finished_on = local_day(at);
    let mut update = vec![
        batch::text(now),
        batch::int(i64::from(listened)),
        batch::text(reading),
        batch::text(now),
        batch::int(i64::from(listened)),
        batch::text(reading),
        batch::text(&finished_on),
        batch::text(read),
        batch::text(now),
        batch::text(read),
        batch::text(now),
        batch::int(user_id),
        batch::text(work_id),
    ];
    update.extend(mark());
    let mut insert = vec![
        batch::int(user_id),
        batch::text(work_id),
        batch::text(now),
        batch::text(read),
        batch::text(now),
        batch::text_opt(listened.then_some(finished_on.as_str())),
        batch::text_opt(listened.then_some(now)),
        batch::text(now),
        batch::text(work_id),
    ];
    insert.extend(mark());
    [
        batch::exec(
            // Every `SET` expression reads the row as it was before this
            // statement.
            &format!(
                "UPDATE user_title_state SET is_finished = 1, finished_changed_at = ?, \
                 reading_dates_changed_at = CASE WHEN finished_on IS NULL \
                 AND (? = 1 OR reading_status = ?) THEN ? ELSE reading_dates_changed_at END, \
                 finished_on = CASE WHEN finished_on IS NULL \
                 AND (? = 1 OR reading_status = ?) THEN ? ELSE finished_on END, \
                 reading_status_changed_at = CASE WHEN reading_status = ? \
                 THEN reading_status_changed_at ELSE ? END, reading_status = ?, \
                 updated_at = ? WHERE user_id = ? AND work_id = ? AND {FINISHED_HERE}"
            ),
            update,
        ),
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO user_title_state \
                 (user_id, work_id, is_finished, finished_changed_at, reading_status, \
                 reading_status_changed_at, finished_on, reading_dates_changed_at, updated_at) \
                 SELECT ?, ?, 1, ?, ?, ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM works WHERE id = ?) \
                 AND {FINISHED_HERE}"
            ),
            insert,
        ),
    ]
}

/// The statements that mark every taste stale when the batch finished the
/// edition ([`FINISHED_HERE`]): a finish is evidence of taste
/// ([`work_finished`] writes it), so a taste built without it is not
/// published and one already stored is built again. A report that
/// finishes nothing moves no counter.
fn finish_is_taste_evidence(user_id: i64, edition_id: &str, now: &str) -> [TypedDbStatement; 2] {
    super::taste_inputs::taste_input_bump_when(
        super::taste_inputs::TasteInputKey::Evidence,
        FINISHED_HERE,
        vec![
            batch::int(user_id),
            batch::text(edition_id),
            batch::text(now),
        ],
    )
}

/// True while the person's progress row in the edition was finished by the
/// batch whose timestamp is bound: binds `user_id`, `edition_id`, the
/// timestamp. Only the statement that finishes a row sets `finished_at`,
/// and only on the unfinished-to-finished transition.
const FINISHED_HERE: &str = "EXISTS (SELECT 1 FROM edition_progress \
     WHERE user_id = ? AND edition_id = ? AND is_finished = 1 AND finished_at = ?)";

/// A query statement that answers one row when the batch finished the
/// edition ([`FINISHED_HERE`]), read back for [`PlaybackChange`].
fn finished_here_probe(user_id: i64, edition_id: &str, now: &str) -> TypedDbStatement {
    batch::query(
        "SELECT user_id FROM edition_progress \
         WHERE user_id = ? AND edition_id = ? AND is_finished = 1 AND finished_at = ?",
        vec![
            batch::int(user_id),
            batch::text(edition_id),
            batch::text(now),
        ],
        1,
    )
}

/// One side of a [`reaches_end_sql`] comparison: an SQL expression and the
/// binds it takes, in order.
struct SqlOperand {
    /// The expression.
    sql: String,
    /// Its binds.
    binds: Vec<DbValue>,
}

impl SqlOperand {
    /// `COALESCE(?, column)`: the bound value, or the row's when absent.
    fn bound_or(value: Option<PlaybackMs>, column: &str) -> Self {
        Self {
            sql: format!("COALESCE(?, {column})"),
            binds: vec![ms_opt(value)],
        }
    }

    /// `COALESCE(?, …)`: the bound runtime, or the row's when `same`, a
    /// condition with its binds, says that it was measured on the audio the
    /// write is about. Another copy's runtime says nothing about where this
    /// one ends.
    fn runtime_or(value: Option<PlaybackMs>, same: (String, Vec<DbValue>)) -> Self {
        let (condition, condition_binds) = same;
        let mut binds = vec![ms_opt(value)];
        binds.extend(condition_binds);
        Self {
            sql: format!("COALESCE(?, CASE WHEN {condition} THEN duration_ms END)"),
            binds,
        }
    }
}

/// The `edition_progress` condition, with its binds, that a row was
/// measured on a copy with `cut`: the same known cut, or unknown for both.
fn on_cut_sql(cut: Option<CopyTimelineCut>) -> (String, Vec<DbValue>) {
    if cut.is_none() {
        return ("lead_in_cut_ms IS NULL".to_owned(), Vec::new());
    }
    let (lead_in, tail) = CopyTimelineCut::to_stored(cut);
    (
        "lead_in_cut_ms = ? AND tail_cut_ms = ?".to_owned(),
        vec![batch::int_opt(lead_in), batch::int_opt(tail)],
    )
}

/// [`reaches_end`] written in SQL-v1, for a statement to decide from the
/// row it changes: true when `duration` is known and above zero and
/// `position` is within its last one percent, or within the last thirty
/// seconds of a recording longer than a minute. A `NULL` duration is
/// unknown and never finished (the predicate is then `NULL`, which a
/// `CASE WHEN` reads as false).
///
/// # Returns
///
/// The predicate and its binds, in order.
fn reaches_end_sql(position: &SqlOperand, duration: &SqlOperand) -> (String, Vec<DbValue>) {
    let (p, d) = (&position.sql, &duration.sql);
    let sql = format!(
        "({d} > 0 AND ({p} >= {d} - {d} / 100 OR ({d} > 60000 AND {p} + {FINISHED_TAIL_MS} >= {d})))"
    );
    let mut binds = Vec::new();
    // In the order the operands appear above.
    for operand in [
        duration, position, duration, duration, duration, position, duration,
    ] {
        binds.extend(operand.binds.iter().cloned());
    }
    (sql, binds)
}

/// The most recording that `listened` of listening plays, in milliseconds:
/// all of it at the fastest speed.
fn play_reach(listened: PlaybackMs) -> i64 {
    i64::try_from(listened.get().saturating_mul(FASTEST_PLAY)).unwrap_or(i64::MAX)
}

/// An optional timeline length as a bind.
fn ms_opt(value: Option<PlaybackMs>) -> DbValue {
    batch::int_opt(value.map(PlaybackMs::stored))
}

impl LibraryStore {
    /// The edition a player asks about, with its work and catalog runtime.
    ///
    /// # Returns
    ///
    /// `None` for an unknown edition.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn playback_edition(&self, edition_id: &str) -> Result<Option<PlaybackEdition>> {
        let Some(edition) = editions::Entity::find_by_id(edition_id.to_string())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let expression = expressions::Entity::find_by_id(edition.expression_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let language = expression
            .as_ref()
            .and_then(|expression| expression.language.as_deref())
            .and_then(bookclerk_resolve::normalize_language);
        let work_id = expression.map(|expression| expression.work_id);
        let runtime = edition
            .duration_minutes
            .and_then(|minutes| u64::try_from(minutes).ok())
            .and_then(|minutes| minutes.checked_mul(60_000))
            .and_then(PlaybackMs::new)
            .filter(|runtime| runtime.get() > 0);
        Ok(Some(PlaybackEdition {
            edition_id: edition.id,
            work_id,
            title: edition.title,
            runtime,
            language,
        }))
    }

    /// One person's progress in one edition.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn edition_progress(
        &self,
        user_id: i64,
        edition_id: &str,
    ) -> Result<Option<EditionProgress>> {
        Ok(
            edition_progress::Entity::find_by_id((user_id, edition_id.to_string()))
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
                .map(map_progress),
        )
    }

    /// One person's progress in each of `editions` they have any in, by
    /// edition ([`Self::edition_progress`] for several).
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub(super) async fn editions_progress(
        &self,
        user_id: i64,
        editions: &[String],
    ) -> Result<HashMap<String, EditionProgress>> {
        Ok(
            super::library_model::find_chunked_by::<_, edition_progress::Entity, _>(
                self,
                editions,
                1,
                |part| {
                    edition_progress::Entity::find()
                        .filter(edition_progress::Column::UserId.eq(user_id))
                        .filter(edition_progress::Column::EditionId.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|row| (row.edition_id.clone(), map_progress(row)))
            .collect(),
        )
    }

    /// One person's progress in one edition as the copy `played` times it,
    /// which is where a session opened there goes on from
    /// ([`Self::open_playback_session`] stores the same move).
    ///
    /// # Returns
    ///
    /// The row, with the position moved when it was measured on a copy with
    /// another cut (and then with no runtime, which was that copy's);
    /// `None` when the person has none.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn edition_progress_on(
        &self,
        user_id: i64,
        edition_id: &str,
        played: PlayedCopy<'_>,
    ) -> Result<Option<EditionProgress>> {
        let Some(row) =
            edition_progress::Entity::find_by_id((user_id, edition_id.to_string()))
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let from = CopyTimelineCut::from_stored(row.lead_in_cut_ms, row.tail_cut_ms);
        let mut progress = map_progress(row);
        let to = self
            .copy_cut(edition_id, played.destination, played.key)
            .await?;
        if let (Some(from), Some(to)) = (from, to) {
            if from != to {
                let runtime = progress.duration.take().map(PlaybackMs::get);
                let moved = from.rebase_within(progress.position.get(), runtime, to);
                progress.position = PlaybackMs::new(moved).unwrap_or(progress.position);
            }
        }
        Ok(Some(progress))
    }

    /// The furthest place one person has heard in an edition, one for each
    /// language they played it in; empty until they have listened.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn furthest_heard(
        &self,
        user_id: i64,
        edition_id: &str,
    ) -> Result<Vec<FurthestHeard>> {
        Ok(read_paged(
            self,
            playback_furthest::Entity::find()
                .filter(playback_furthest::Column::UserId.eq(user_id))
                .filter(playback_furthest::Column::EditionId.eq(edition_id)),
            None,
        )
        .await?
        .into_iter()
        .map(map_furthest)
        .collect())
    }

    /// The furthest place one person has heard in the language of their
    /// stored position, on the copy that position was measured on, as a
    /// record for another library states it beside the position; `None`
    /// when they have not listened in that language.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub(super) async fn furthest_beside_position(
        &self,
        user_id: i64,
        edition_id: &str,
    ) -> Result<Option<PlaybackMs>> {
        let Some(row) = edition_progress::Entity::find_by_id((user_id, edition_id.to_string()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let cut = CopyTimelineCut::from_stored(row.lead_in_cut_ms, row.tail_cut_ms);
        let furthest = playback_furthest::Entity::find_by_id((
            user_id,
            edition_id.to_string(),
            row.language,
        ))
        .one(&self.db)
        .await
        .map_err(LibraryError::Orm)?;
        Ok(furthest.map(|row| map_furthest(row).on_copy(cut)))
    }

    /// A page of one person's progress rows, most recently played first.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The listener.
    /// * `include_finished` - False lists only editions not yet finished
    ///   (Continue listening).
    /// * `after` - The last row of the page before; `None` for the first.
    /// * `limit` - Most rows to return.
    ///
    /// # Returns
    ///
    /// The rows, and the cursor of the next page when there may be one.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn list_edition_progress(
        &self,
        user_id: i64,
        include_finished: bool,
        after: Option<&ProgressCursor>,
        limit: u64,
    ) -> Result<(Vec<EditionProgress>, Option<ProgressCursor>)> {
        use edition_progress::Column as P;
        let mut select = edition_progress::Entity::find().filter(P::UserId.eq(user_id));
        if !include_finished {
            select = select.filter(P::IsFinished.eq(0));
        }
        if let Some(after) = after {
            select = select.filter(
                Condition::any()
                    .add(P::UpdatedAt.lt(after.updated_at.as_str()))
                    .add(
                        Condition::all()
                            .add(P::UpdatedAt.eq(after.updated_at.as_str()))
                            .add(P::EditionId.gt(after.edition_id.as_str())),
                    ),
            );
        }
        // Read in pages of the database plugin's own result size, so a
        // page of the list is never one reply larger than it allows.
        let mut rows = read_paged(
            self,
            select
                .order_by_desc(P::UpdatedAt)
                .order_by_asc(P::EditionId),
            Some(limit.saturating_add(1)),
        )
        .await?;
        let more = u64::try_from(rows.len()).unwrap_or(u64::MAX) > limit;
        if more {
            rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        }
        let next = if more {
            rows.last().map(|row| ProgressCursor {
                updated_at: row.updated_at.clone(),
                edition_id: row.edition_id.clone(),
            })
        } else {
            None
        };
        Ok((rows.into_iter().map(map_progress).collect(), next))
    }

    /// Sets one person's progress in one edition outright, with no
    /// session: a seek from the book's page, Mark finished or Start over.
    ///
    /// The position is one on the copy the row's was measured on; give one
    /// read on a known copy to [`Self::set_edition_progress_on`].
    ///
    /// The row is created when the person has none. Finishing also sets
    /// the work's finished flag when `work_id` is given. One atomic batch;
    /// nothing is written for an unknown edition on an engine that checks
    /// foreign keys, which is then the returned error.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The listener.
    /// * `edition_id` - The edition.
    /// * `work_id` - The edition's work, for the finished flag.
    /// * `edit` - What to store.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn set_edition_progress(
        &self,
        user_id: i64,
        edition_id: &str,
        work_id: Option<&str>,
        edit: &EditionProgressEdit,
    ) -> Result<PlaybackChange> {
        let copy = PositionCopy::AsStored;
        self.store_edition_progress(user_id, edition_id, work_id, edit, copy, None)
            .await
    }

    /// [`Self::set_edition_progress`] with a position measured on the copy
    /// `played`, the one a player here plays.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn set_edition_progress_on(
        &self,
        user_id: i64,
        edition_id: &str,
        work_id: Option<&str>,
        edit: &EditionProgressEdit,
        played: PlayedCopy<'_>,
    ) -> Result<PlaybackChange> {
        let copy = PositionCopy::On(played);
        self.store_edition_progress(user_id, edition_id, work_id, edit, copy, None)
            .await
    }

    /// [`Self::set_edition_progress`] with a position measured on a copy
    /// nobody can name, such as one played here while the destinations
    /// could not be read. A position other than the row's own is then on a
    /// copy whose cut is unknown.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn set_edition_progress_on_unknown_copy(
        &self,
        user_id: i64,
        edition_id: &str,
        work_id: Option<&str>,
        edit: &EditionProgressEdit,
    ) -> Result<PlaybackChange> {
        let copy = PositionCopy::Unknown;
        self.store_edition_progress(user_id, edition_id, work_id, edit, copy, None)
            .await
    }

    /// The batch behind [`Self::set_edition_progress`], for a position
    /// measured on `copy`, which someone may have listened up to in a
    /// session the library did not see.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The listener.
    /// * `edition_id` - The edition.
    /// * `work_id` - The edition's work, for the finished flag.
    /// * `edit` - What to store.
    /// * `copy` - The copy the position was measured on.
    /// * `heard` - The listening that ended there, which dates a finish and
    ///   moves the shelf as [`Self::record_offline_listening`] does, in the
    ///   same batch. `None` for progress set outright.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn store_edition_progress(
        &self,
        user_id: i64,
        edition_id: &str,
        work_id: Option<&str>,
        edit: &EditionProgressEdit,
        copy: PositionCopy<'_>,
        heard: Option<OfflineListening>,
    ) -> Result<PlaybackChange> {
        let cut = match copy {
            PositionCopy::AsStored => PositionCut::AsStored,
            PositionCopy::On(played) => PositionCut::Of(
                self.copy_cut(edition_id, played.destination, played.key)
                    .await?,
            ),
            PositionCopy::Unknown => PositionCut::Of(None),
        };
        let now = now_str();
        let by = heard.map_or(FinishedBy::Edit, |heard| {
            FinishedBy::Listening(heard.at.min(parse_dt(&now)))
        });
        // Before the finish, so listening that also finished the work leaves
        // it on read.
        let mut statements = match (work_id, heard) {
            (Some(work_id), Some(heard)) => offline_reading(user_id, work_id, heard, &now),
            _ => Vec::new(),
        };
        let shelving = statements.len();
        let write = progress_statements(
            user_id,
            edition_id,
            work_id,
            edit,
            ProgressWrite {
                now: &now,
                position_at: None,
                cut,
                by,
            },
        );
        let (probe, browse) = (shelving + write.probe, shelving + write.browse);
        statements.extend(write.statements);
        if let (Some(position), Some(heard)) = (edit.position, heard) {
            let stored = edition_progress::Entity::find_by_id((user_id, edition_id.to_string()))
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            let cut = self
                .kept_cut(edition_id, stored.as_ref(), position, cut)
                .await?;
            let place = HeardPlace {
                user_id,
                edition_id,
                // The write keeps the row's language, so that is the place's.
                language: stored
                    .as_ref()
                    .map(|row| row.language.as_str())
                    .filter(|code| !code.is_empty()),
                position,
                cut,
            };
            statements.extend(place.raise_offline(heard.listened, &now));
        }
        statements.extend(person_change(
            user_id,
            PersonKind::Progress,
            edition_id,
            &now,
        ));
        // A finish crosses links as a title-state record.
        if let Some(work_id) = work_id {
            statements.extend(person_change(
                user_id,
                PersonKind::TitleState,
                work_id,
                &now,
            ));
        }
        let operation_id = format!("edition-progress-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        if let Some(work_id) = work_id {
            self.record_browse_change(&reply, browse, work_id);
        }
        let became_finished = !batch::rows(&reply, probe).is_empty();
        let progress = self
            .edition_progress(user_id, edition_id)
            .await?
            .ok_or_else(|| {
                LibraryError::Other(anyhow::anyhow!("playback progress was not stored"))
            })?;
        let change = PlaybackChange {
            progress,
            became_finished,
        };
        let origin = heard.map_or(ChangeOrigin::Patron, |heard| heard.origin);
        self.publish_progress_change(&change, work_id, None, true, origin)
            .await;
        if became_finished || heard.is_some() {
            self.publish_shelf_moved(user_id, work_id, &now, origin)
                .await;
        }
        Ok(change)
    }

    /// The cut [`progress_statements`] leaves in the row for a position it
    /// stores, for a place kept beside it ([`HeardPlace`]).
    ///
    /// # Arguments
    ///
    /// * `edition_id` - The edition.
    /// * `row` - The row before the write; `None` when there is none yet.
    /// * `position` - The position being stored.
    /// * `cut` - The copy it was measured on.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn kept_cut(
        &self,
        edition_id: &str,
        row: Option<&edition_progress::Model>,
        position: PlaybackMs,
        cut: PositionCut,
    ) -> Result<Option<CopyTimelineCut>> {
        use edition_copies::Column as C;
        let own =
            row.and_then(|row| CopyTimelineCut::from_stored(row.lead_in_cut_ms, row.tail_cut_ms));
        match cut {
            PositionCut::Of(Some(cut)) => Ok(Some(cut)),
            PositionCut::Of(None) => {
                Ok(own.filter(|_| row.is_some_and(|row| row.position_ms == position.stored())))
            }
            PositionCut::AsStored if own.is_some() => Ok(own),
            PositionCut::AsStored if row.is_some_and(|row| row.position_ms != 0) => Ok(None),
            // The copy `edition_cut_sql` names.
            PositionCut::AsStored => Ok(edition_copies::Entity::find()
                .filter(C::EditionId.eq(edition_id))
                .filter(C::State.eq("stored"))
                .filter(C::LeadInCutMs.is_not_null())
                .order_by_asc(C::Destination)
                .order_by_asc(C::CopyFormat)
                .order_by_asc(C::CopyQuality)
                .order_by_asc(C::CopyLanguage)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
                .and_then(|copy| {
                    CopyTimelineCut::from_stored(copy.lead_in_cut_ms, copy.tail_cut_ms)
                })),
        }
    }

    /// Forgets one person's progress in one edition. The work's finished
    /// flag is left as it is.
    ///
    /// # Returns
    ///
    /// True when a row was removed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn delete_edition_progress(&self, user_id: i64, edition_id: &str) -> Result<bool> {
        let mut statements = progress_delete_statements(user_id, edition_id);
        statements.extend(person_change(
            user_id,
            PersonKind::Progress,
            edition_id,
            &now_str(),
        ));
        let operation_id = format!("edition-progress-delete-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(batch::rows_affected(&reply, 0) > 0)
    }

    /// Opens a play session and answers it.
    ///
    /// The session starts where the person's progress is, or at the start
    /// when they have none or had finished the edition (playing a finished
    /// edition again starts it over and clears the edition's finished
    /// flag; the work stays finished). One atomic batch.
    ///
    /// # Errors
    ///
    /// Returns the database error, for example for an unknown edition on
    /// an engine that checks foreign keys.
    pub async fn open_playback_session(
        &self,
        new: NewPlaybackSession<'_>,
    ) -> Result<PlaybackSession> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_str();
        // What the copy being played leaves out of the store's timeline: a
        // position measured on a copy that leaves out another part starts
        // at the same place in the recording.
        let cut = self
            .copy_cut(new.edition_id, new.played.destination, new.played.key)
            .await?;
        let (lead_in_cut, tail_cut) = CopyTimelineCut::to_stored(cut);
        let client_name = truncated(new.client_name.trim(), MAX_PLAYER_NAME_BYTES);
        let mut statements = vec![
            batch::exec(
                "INSERT OR IGNORE INTO edition_progress \
                 (user_id, edition_id, position_ms, is_finished, started_at, updated_at) \
                 VALUES (?, ?, 0, 0, ?, ?)",
                vec![
                    batch::int(new.user_id),
                    batch::text(new.edition_id),
                    batch::text(&now),
                    batch::text(&now),
                ],
            ),
        ];
        if let Some(cut) = cut {
            statements.push(rebase_progress(
                new.edition_id,
                RebasedPositions::Listener(new.user_id),
                cut,
            ));
        }
        // A place stored before positions named their language was
        // measured on the default stream: say so, so that the guard in
        // `sync_playback_session` keeps it from a language only looked at.
        // Only for a session that plays a language: a file with one stream
        // records none and goes on matching an unlabelled place.
        if let (Some(_), Some(default)) = (new.language, new.default_language) {
            statements.push(batch::exec(
                "UPDATE edition_progress SET language = ? \
                 WHERE user_id = ? AND edition_id = ? AND COALESCE(language, '') = ''",
                vec![
                    batch::text(default),
                    batch::int(new.user_id),
                    batch::text(new.edition_id),
                ],
            ));
        }
        statements.extend([
            // The start is decided from the row as this statement finds
            // it, not from an earlier read, so a report landing just
            // before the batch is where the session starts: a finished
            // edition starts over, any other goes on from its position.
            match new.start {
                None => batch::exec(
                    "UPDATE edition_progress SET \
                     position_ms = CASE WHEN is_finished = 1 THEN 0 ELSE position_ms END, \
                     position_changed_at = CASE WHEN is_finished = 1 AND position_ms <> 0 \
                     THEN ? ELSE position_changed_at END, \
                     is_finished = 0, updated_at = ? \
                     WHERE user_id = ? AND edition_id = ?",
                    vec![
                        batch::text(&now),
                        batch::text(&now),
                        batch::int(new.user_id),
                        batch::text(new.edition_id),
                    ],
                ),
                // A start from another timeline: the stored position is
                // that timeline's until the session's first report.
                Some(_) => batch::exec(
                    "UPDATE edition_progress SET is_finished = 0, updated_at = ? \
                     WHERE user_id = ? AND edition_id = ?",
                    vec![
                        batch::text(&now),
                        batch::int(new.user_id),
                        batch::text(new.edition_id),
                    ],
                ),
            },
            batch::exec(
                &format!(
                    "INSERT INTO playback_sessions \
                     (id, user_id, edition_id, serving_node_id, destination, files_digest, \
                      client_kind, client_name, start_position_ms, position_ms, listened_ms, \
                      started_at, updated_at, language, lead_in_cut_ms, tail_cut_ms, run_from_ms) \
                     SELECT ?, ?, ?, ?, ?, ?, ?, ?, {start}, {start}, 0, ?, ?, ?, ?, ?, {start} \
                     FROM edition_progress WHERE user_id = ? AND edition_id = ?",
                    // A position a report measured in another language
                    // since the caller chose this one is not this
                    // timeline's: the session starts at the beginning.
                    start = match (new.start, new.language) {
                        (Some(_), _) => "?",
                        (None, Some(_)) => {
                            "CASE WHEN language = ? OR language = '' THEN position_ms ELSE 0 END"
                        }
                        (None, None) => "position_ms",
                    },
                ),
                {
                    let mut binds = vec![
                        batch::text(&id),
                        batch::int(new.user_id),
                        batch::text(new.edition_id),
                        batch::text(new.serving_node_id),
                        batch::text(new.played.destination),
                        batch::text(new.files_digest),
                        batch::text(new.client_kind.as_str()),
                        batch::text(client_name),
                    ];
                    let start = match (new.start, new.language) {
                        (Some(start), _) => Some(batch::int(start.stored())),
                        (None, Some(language)) => Some(batch::text(language)),
                        (None, None) => None,
                    };
                    binds.extend(start.clone());
                    binds.extend(start.clone());
                    binds.extend([
                        batch::text(&now),
                        batch::text(&now),
                        batch::text(new.language.unwrap_or_default()),
                        batch::int_opt(lead_in_cut),
                        batch::int_opt(tail_cut),
                    ]);
                    binds.extend(start);
                    binds.extend([
                        batch::int(new.user_id),
                        batch::text(new.edition_id),
                    ]);
                    binds
                },
            ),
            bump(LiveTopic::Playback),
        ]);
        statements.extend(person_change(
            new.user_id,
            PersonKind::Progress,
            new.edition_id,
            &now,
        ));
        let operation_id = format!("playback-open-{id}");
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        self.playback_session(&id)
            .await?
            .ok_or_else(|| LibraryError::Other(anyhow::anyhow!("the play session was not stored")))
    }

    /// The language of a person's newest open session of an edition on a
    /// player of `kind`: what that player is playing now, so a file it
    /// reads in ranges keeps one language however the stored position
    /// moves meanwhile.
    ///
    /// # Returns
    ///
    /// `None` when no such session is open; `Some(None)` for one that
    /// plays no language.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn open_session_language(
        &self,
        user_id: i64,
        edition_id: &str,
        kind: PlayerKind,
    ) -> Result<Option<Option<String>>> {
        use playback_sessions::Column as S;
        Ok(playback_sessions::Entity::find()
            .filter(S::UserId.eq(user_id))
            .filter(S::EditionId.eq(edition_id))
            .filter(S::ClientKind.eq(kind.as_str()))
            .filter(S::ClosedAt.is_null())
            .order_by_desc(S::StartedAt)
            .order_by_desc(S::Id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(|row| Some(row.language).filter(|language| !language.is_empty())))
    }

    /// One play session by id.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn playback_session(&self, id: &str) -> Result<Option<PlaybackSession>> {
        Ok(playback_sessions::Entity::find_by_id(id.to_string())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_session))
    }

    /// Records a player's report for an open session: the position, the
    /// time listened since the last report and, with `close`, its end.
    ///
    /// The person's progress moves with it. When the position reaches the
    /// recording's end ([`reaches_end`]) the edition is marked finished,
    /// and so is its work when `work_id` is given. One atomic batch, in
    /// which the progress only moves if the session was still open.
    ///
    /// # Arguments
    ///
    /// * `session` - The session, as read just before.
    /// * `work_id` - The edition's work, for the finished flag.
    /// * `sync` - The player's report.
    ///
    /// # Returns
    ///
    /// `None` when the session had already closed; nothing is written
    /// then.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn sync_playback_session(
        &self,
        session: &PlaybackSession,
        work_id: Option<&str>,
        sync: &PlaybackSync,
    ) -> Result<Option<PlaybackChange>> {
        if session.closed_at.is_some() {
            return Ok(None);
        }
        let now = now_str();
        // Only the report that takes the session past the mark moves the
        // shelf, so a shelf the person picks while listening stays. The
        // batch decides that from the row ([`HEARD_ENOUGH_HERE`]):
        // `session` may miss time an overlapping report has added since it
        // was read, so its total only rules out a session already past it.
        let may_start = work_id.is_some() && session.listened < READING_AFTER;
        let started_on = if may_start {
            Some(self.listening_since(session).await?)
        } else {
            None
        };
        let open_session = SESSION_MOVED;
        // A position kept in another language, or in none (measured on a
        // stream that names no language, or stored before positions named
        // theirs and not labelled by an open since), stays until this
        // session has been listened to: a language the listener only
        // looked at (opened paused, then left) does not take the place
        // over. A place at the start has nothing to lose.
        let listened_in_language = "(COALESCE(language, '') = ? OR position_ms = 0 \
             OR EXISTS (SELECT 1 FROM playback_sessions WHERE id = ? AND listened_ms > 0))";
        // Whether the report finishes the edition is decided by the
        // progress update from the row as it finds it: the runtime is the
        // report's, else the row's (which an overlapping report may just
        // have stored), and only an unfinished row is finished.
        // The row's runtime stands in only when it was measured in the
        // session's language and on a copy cut like the session's: another
        // recording's or copy's length says nothing about this one's end.
        let language = session.language.as_deref().unwrap_or_default();
        let (on_cut, on_cut_binds) = on_cut_sql(session.cut);
        let mut same_audio_binds = vec![batch::text(language)];
        same_audio_binds.extend(on_cut_binds);
        let duration = SqlOperand::runtime_or(
            sync.duration,
            (format!("language = ? AND {on_cut}"), same_audio_binds),
        );
        let (reaches, reaches_binds) = reaches_end_sql(
            &SqlOperand {
                sql: "?".into(),
                binds: vec![batch::int(sync.position.stored())],
            },
            &duration,
        );
        let finishes = format!("is_finished = 0 AND {reaches}");
        let duration_sql = &duration.sql;
        let mut progress_binds = vec![
            batch::int(sync.position.stored()),
            batch::text(language),
        ];
        progress_binds.extend(duration.binds.iter().cloned());
        progress_binds.extend(reaches_binds.iter().cloned());
        progress_binds.extend(reaches_binds.iter().cloned());
        let (lead_in_cut, tail_cut) = CopyTimelineCut::to_stored(session.cut);
        progress_binds.extend([
            batch::text(&now),
            batch::int(sync.position.stored()),
            batch::text(&now),
            batch::text(&now),
            batch::int_opt(lead_in_cut),
            batch::int_opt(tail_cut),
            batch::int(session.user_id),
            batch::text(&session.edition_id),
            batch::text(&session.id),
            batch::text(&now),
            batch::text(language),
            batch::text(&session.id),
        ]);
        // What the report passed faster than a player plays, and whether
        // the listener went on without a jump: forward, with something
        // heard, and with no more than a little passed that way since the
        // part being heard began.
        let position = batch::int(sync.position.stored());
        let reach = batch::int(play_reach(sync.listened));
        let skipped = "(CASE WHEN ? - position_ms > ? THEN ? - position_ms - ? ELSE 0 END)";
        let skipped_binds = [
            position.clone(),
            reach.clone(),
            position.clone(),
            reach.clone(),
        ];
        let goes_on = format!(
            "(position_ms = ? OR (? > 0 AND position_ms < ? AND run_skipped_ms + {skipped} <= ?))"
        );
        let mut goes_on_binds = vec![
            position.clone(),
            batch::int(sync.listened.stored()),
            position.clone(),
        ];
        goes_on_binds.extend(skipped_binds.iter().cloned());
        goes_on_binds.push(batch::int(RUN_SLACK_MS));
        let mut session_binds = vec![position.clone()];
        session_binds.extend(goes_on_binds.iter().cloned());
        session_binds.push(position);
        session_binds.extend(goes_on_binds);
        session_binds.extend(skipped_binds);
        session_binds.extend([
            batch::int(sync.listened.stored()),
            batch::int(PlaybackMs(MAX_PLAYBACK_MS).stored()),
            batch::int(PlaybackMs(MAX_PLAYBACK_MS).stored()),
            batch::int(sync.listened.stored()),
            batch::text(&now),
            batch::int(i64::from(sync.close)),
            batch::text(&now),
            batch::text(&session.id),
            batch::int(session.user_id),
        ]);
        let mut statements = vec![
            // The person may have forgotten their progress while the
            // session played: the next report starts the row again, as
            // long as the session is still open.
            batch::exec(
                "INSERT OR IGNORE INTO edition_progress \
                 (user_id, edition_id, position_ms, is_finished, started_at, updated_at) \
                 SELECT ?, ?, 0, 0, ?, ? WHERE EXISTS (SELECT 1 FROM playback_sessions \
                 WHERE id = ? AND user_id = ? AND closed_at IS NULL)",
                vec![
                    batch::int(session.user_id),
                    batch::text(&session.edition_id),
                    batch::text(&now),
                    batch::text(&now),
                    batch::text(&session.id),
                    batch::int(session.user_id),
                ],
            ),
            // Time listened is added to the stored total inside the
            // statement, so two reports that overlap both count.
            batch::exec(
                &format!(
                    "UPDATE playback_sessions SET position_ms = ?, \
                     run_from_ms = CASE WHEN {goes_on} THEN run_from_ms ELSE ? END, \
                     run_skipped_ms = CASE WHEN {goes_on} THEN run_skipped_ms + {skipped} \
                     ELSE 0 END, \
                     listened_ms = CASE WHEN listened_ms + ? > ? THEN ? \
                     ELSE listened_ms + ? END, \
                     updated_at = ?, \
                     closed_at = CASE WHEN ? = 1 THEN ? ELSE closed_at END \
                     WHERE id = ? AND user_id = ? AND closed_at IS NULL"
                ),
                session_binds,
            ),
            // Every `SET` expression reads the row as it was before this
            // statement, so `finished_at` is stamped exactly on the
            // unfinished-to-finished transition, and only while the
            // session moved in this batch.
            batch::exec(
                &format!(
                    "UPDATE edition_progress SET position_ms = ?, language = ?, \
                     duration_ms = {duration_sql}, \
                     is_finished = CASE WHEN {finishes} THEN 1 ELSE is_finished END, \
                     finished_at = CASE WHEN {finishes} THEN ? ELSE finished_at END, \
                     position_changed_at = CASE WHEN position_ms = ? \
                     THEN position_changed_at ELSE ? END, \
                     updated_at = ?, lead_in_cut_ms = ?, tail_cut_ms = ? \
                     WHERE user_id = ? AND edition_id = ? AND {open_session} \
                     AND {listened_in_language}"
                ),
                progress_binds,
            ),
        ];
        statements.extend(
            HeardPlace {
                user_id: session.user_id,
                edition_id: &session.edition_id,
                language: session.language.as_deref(),
                position: sync.position,
                cut: session.cut,
            }
            .raise_in_session(&session.id, &now),
        );
        if let Some(work_id) = work_id {
            // Before the finish, so a session that starts and finishes a
            // book leaves it on read with both days.
            if let Some(started_on) = started_on.as_deref() {
                statements.extend(work_reading(
                    session.user_id,
                    work_id,
                    started_on,
                    &now,
                    HEARD_ENOUGH_HERE,
                    &[
                        batch::text(&session.id),
                        batch::text(&now),
                        batch::int(READING_AFTER.stored()),
                        batch::int(sync.listened.stored()),
                        batch::int(READING_AFTER.stored()),
                    ],
                ));
            }
            statements.extend(work_finished(
                session.user_id,
                work_id,
                &session.edition_id,
                &now,
                FinishedBy::Listening(parse_dt(&now)),
            ));
            statements.extend(finish_is_taste_evidence(
                session.user_id,
                &session.edition_id,
                &now,
            ));
        }
        let probe = statements.len();
        statements.push(finished_here_probe(
            session.user_id,
            &session.edition_id,
            &now,
        ));
        // A finish changes which Library pages list the work.
        let browse = statements.len();
        if work_id.is_some() {
            statements.extend(super::library_index::browse_bump(Some(
                finished_here_probe(session.user_id, &session.edition_id, &now),
            )));
        }
        // A close bumps; so does a report that finished the edition, as
        // the batch decided it.
        statements.push(if sync.close {
            bump(LiveTopic::Playback)
        } else {
            bump_if_any(
                LiveTopic::Playback,
                finished_here_probe(session.user_id, &session.edition_id, &now),
            )
        });
        // Only when the session moved: a report a close overtook wrote
        // no progress.
        let moved = [batch::text(&session.id), batch::text(&now)];
        statements.extend(person_change_if(
            session.user_id,
            PersonKind::Progress,
            &session.edition_id,
            &now,
            SESSION_MOVED,
            &moved,
        ));
        if let Some(work_id) = work_id {
            statements.extend(person_change_if(
                session.user_id,
                PersonKind::TitleState,
                work_id,
                &now,
                SESSION_MOVED,
                &moved,
            ));
        }
        // When it was heard, by quarter hour. A report covers a few
        // seconds, so nearly always one slot or two; the rest of a long
        // one, sent after the player was cut off, follows in batches of
        // its own once the report is known to count.
        let heard = heard_until(parse_dt(&now), session.started_at, sync.listened);
        let (caught_up, latest) = heard.split_at(heard.len().saturating_sub(SLOTS_IN_REPORT));
        statements.extend(add_slots(
            session.user_id,
            &session.id,
            &session.edition_id,
            latest,
            SESSION_MOVED,
            &moved,
        ));
        let operation_id = format!("playback-sync-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        // Statement 1 is the session's own update.
        if batch::rows_affected(&reply, 1) == 0 {
            return Ok(None);
        }
        if !caught_up.is_empty() {
            let kept = self.write_slots(add_slots(
                session.user_id,
                &session.id,
                &session.edition_id,
                caught_up,
                "EXISTS (SELECT 1 FROM playback_sessions WHERE id = ?)",
                &moved[..1],
            ))
            .await;
            // The report itself is stored: a player told that it failed
            // would send it again, and its time would count twice.
            if let Err(err) = kept {
                tracing::warn!(
                    error = %err,
                    session = %session.id,
                    "part of a long listening report is missing from the stats"
                );
            }
        }
        if let Some(work_id) = work_id {
            self.record_browse_change(&reply, browse, work_id);
        }
        let became_finished = !batch::rows(&reply, probe).is_empty();
        let progress = self
            .edition_progress(session.user_id, &session.edition_id)
            .await?
            .ok_or_else(|| {
                LibraryError::Other(anyhow::anyhow!("playback progress was not stored"))
            })?;
        let change = PlaybackChange {
            progress,
            became_finished,
        };
        self.publish_progress_change(&change, work_id, Some(&session.id), sync.close, ChangeOrigin::Patron)
            .await;
        if became_finished || may_start {
            self.publish_shelf_moved(session.user_id, work_id, &now, ChangeOrigin::Patron)
                .await;
        }
        Ok(Some(change))
    }

    /// The day the person started listening to the edition `session` plays:
    /// that of their first session with [`READING_AFTER_MS`] heard, else
    /// this session's. A book they were part way through before shelves
    /// followed listening keeps its real start.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn listening_since(&self, session: &PlaybackSession) -> Result<String> {
        use playback_sessions::Column as S;
        let first = playback_sessions::Entity::find()
            .filter(S::UserId.eq(session.user_id))
            .filter(S::EditionId.eq(&session.edition_id))
            .filter(S::ListenedMs.gte(READING_AFTER.stored()))
            .order_by_asc(S::StartedAt)
            .order_by_asc(S::Id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(|row| parse_dt(&row.started_at));
        Ok(local_day(first.map_or(session.started_at, |at| {
            at.min(session.started_at)
        })))
    }

    /// Records listening the library did not see whose position is not worth
    /// keeping, because the person has listened elsewhere since: with
    /// `READING_AFTER_MS` heard, the work goes on their reading shelf as
    /// [`Self::sync_playback_session`] puts it there, unless its shelf
    /// changed after the session. Listening whose position is stored goes to
    /// [`Self::store_edition_progress`], which does both in one batch.
    ///
    /// # Returns
    ///
    /// True when the shelf moved.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn record_offline_listening(
        &self,
        user_id: i64,
        work_id: &str,
        heard: OfflineListening,
    ) -> Result<bool> {
        let now = now_str();
        let mut statements = offline_reading(user_id, work_id, heard, &now);
        let shelving = statements.len();
        if shelving == 0 {
            return Ok(false);
        }
        statements.extend(person_change_if(
            user_id,
            PersonKind::TitleState,
            work_id,
            &now,
            "EXISTS (SELECT 1 FROM user_title_state \
             WHERE user_id = ? AND work_id = ? AND updated_at = ?)",
            &[
                batch::int(user_id),
                batch::text(work_id),
                batch::text(&now),
            ],
        ));
        let operation_id = format!("playback-offline-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        let moved = (0..shelving).any(|index| batch::rows_affected(&reply, index) > 0);
        if moved {
            self.publish_shelf_moved(user_id, Some(work_id), &now, heard.origin)
                .await;
        }
        Ok(moved)
    }

    /// Publishes what a write of a patron's own progress changed:
    /// `progress_updated` when `updated`, and `progress_finished` when it
    /// finished the edition.
    async fn publish_progress_change(
        &self,
        change: &PlaybackChange,
        work_id: Option<&str>,
        session_id: Option<&str>,
        updated: bool,
        origin: ChangeOrigin<'_>,
    ) {
        let progress = &change.progress;
        let mut events = Vec::new();
        if updated {
            events.push(ProgressEvent::Updated);
        }
        if change.became_finished {
            events.push(ProgressEvent::Finished);
        }
        for event in events {
            self.publish_progress_event(
                event,
                progress,
                work_id,
                session_id,
                origin,
            )
            .await;
        }
    }

    /// Publishes the shelf the write stamped `now` moved the work to, if it
    /// moved it: listening puts a book on *reading*, a finish on *read*.
    async fn publish_shelf_moved(
        &self,
        user_id: i64,
        work_id: Option<&str>,
        now: &str,
        origin: ChangeOrigin<'_>,
    ) {
        if let Some(work_id) = work_id {
            self.publish_shelf_moved_at(user_id, work_id, now, origin)
                .await;
        }
    }

    /// One person's bookmarks in one edition, in timeline order.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn list_bookmarks(&self, user_id: i64, edition_id: &str) -> Result<Vec<Bookmark>> {
        use bookmarks::Column as B;
        let select = bookmarks::Entity::find()
            .filter(B::UserId.eq(user_id))
            .filter(B::EditionId.eq(edition_id))
            .order_by_asc(B::PositionMs);
        // Paged like the progress list: the primary key, the bookmark's
        // id, is the tie-break `read_paged` appends.
        Ok(read_paged(self, select, Some(MAX_BOOKMARKS_PER_EDITION))
            .await?
            .into_iter()
            .map(map_bookmark)
            .collect())
    }

    /// One bookmark by id.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn bookmark(&self, id: &str) -> Result<Option<Bookmark>> {
        Ok(bookmarks::Entity::find_by_id(id.to_string())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_bookmark))
    }

    /// Adds a bookmark for one person in one edition.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The person.
    /// * `edition_id` - The edition.
    /// * `place` - The place to mark.
    /// * `title` - Their note; at most [`MAX_BOOKMARK_TITLE_BYTES`] bytes
    ///   are kept.
    ///
    /// # Returns
    ///
    /// The bookmark, or `None` when the person already keeps
    /// [`MAX_BOOKMARKS_PER_EDITION`] in the edition.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn add_bookmark(
        &self,
        user_id: i64,
        edition_id: &str,
        place: BookmarkPlace<'_>,
        title: &str,
    ) -> Result<Option<Bookmark>> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_str();
        let cap = i64::try_from(MAX_BOOKMARKS_PER_EDITION).unwrap_or(i64::MAX);
        let mut statements = vec![
            // The topic's row is written first, so two additions from
            // different database sessions queue on it and the second
            // counts the first's bookmark: the cap holds across nodes.
            bump(LiveTopic::Playback),
            batch::exec(
                "INSERT INTO bookmarks \
                 (id, user_id, edition_id, position_ms, language, title, created_at, \
                  updated_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ? WHERE \
                 (SELECT COUNT(*) FROM bookmarks WHERE user_id = ? AND edition_id = ?) < ?",
                vec![
                    batch::text(&id),
                    batch::int(user_id),
                    batch::text(edition_id),
                    batch::int(place.position.stored()),
                    batch::text(place.language.unwrap_or_default()),
                    batch::text(truncated(title.trim(), MAX_BOOKMARK_TITLE_BYTES)),
                    batch::text(&now),
                    batch::text(&now),
                    batch::int(user_id),
                    batch::text(edition_id),
                    batch::int(cap),
                ],
            ),
        ];
        statements.extend(person_change(user_id, PersonKind::Bookmark, &id, &now));
        let operation_id = format!("bookmark-add-{id}");
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        // Statement 1 is the insert.
        if batch::rows_affected(&reply, 1) == 0 {
            return Ok(None);
        }
        self.bookmark(&id).await
    }

    /// Changes one of a person's bookmarks.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The person; another person's bookmark is not found.
    /// * `id` - The bookmark.
    /// * `place` - The new place, with its language; `None` keeps both.
    /// * `title` - The new note; `None` keeps it.
    ///
    /// # Returns
    ///
    /// The bookmark after the change, or `None` when the person has no
    /// such bookmark.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn edit_bookmark(
        &self,
        user_id: i64,
        id: &str,
        place: Option<BookmarkPlace<'_>>,
        title: Option<&str>,
    ) -> Result<Option<Bookmark>> {
        let now = now_str();
        let title = title.map(|title| truncated(title.trim(), MAX_BOOKMARK_TITLE_BYTES));
        let mut statements = vec![
            batch::exec(
                "UPDATE bookmarks SET position_ms = COALESCE(?, position_ms), \
                 language = COALESCE(?, language), title = COALESCE(?, title), \
                 updated_at = ? WHERE id = ? AND user_id = ?",
                vec![
                    ms_opt(place.map(|place| place.position)),
                    match place {
                        Some(place) => batch::text(place.language.unwrap_or_default()),
                        None => DbValue::Null(DbType::Text),
                    },
                    match title {
                        Some(title) => batch::text(title),
                        None => DbValue::Null(DbType::Text),
                    },
                    batch::text(&now),
                    batch::text(id),
                    batch::int(user_id),
                ],
            ),
            bump(LiveTopic::Playback),
        ];
        statements.extend(person_change(user_id, PersonKind::Bookmark, id, &now));
        let operation_id = format!("bookmark-edit-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        if batch::rows_affected(&reply, 0) == 0 {
            return Ok(None);
        }
        self.bookmark(id).await
    }

    /// Removes one of a person's bookmarks.
    ///
    /// # Returns
    ///
    /// True when a bookmark of theirs was removed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn delete_bookmark(&self, user_id: i64, id: &str) -> Result<bool> {
        let mut statements = bookmark_delete_statements(user_id, id);
        statements.extend(person_change(user_id, PersonKind::Bookmark, id, &now_str()));
        let operation_id = format!("bookmark-delete-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(batch::rows_affected(&reply, 0) > 0)
    }
}
