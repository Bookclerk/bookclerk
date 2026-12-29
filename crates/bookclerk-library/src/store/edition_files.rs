//! Every file key an edition has, per output destination (`edition_files`).
//!
//! Files belong to editions, not to the account rows that hold them
//! (library data model ADR, `docs/adr/library-data-model.md`,
//! section 3): two accounts holding one edition share its files, and an
//! acquire of one of them serves both. Library rows record only a title's
//! primary audio and PDF keys, but an acquire also writes chapter or part
//! files and sidecars, and a naming template may put several titles in one
//! folder. This table records each of those keys against the edition that
//! wrote it, so an acquire can give a second edition its own path.
//!
//! An acquire run on this node records each key just before it writes the
//! file ([`LibraryStore::record_edition_file`]; the file is the edition's
//! from then on, whichever edition had it before). A copy a branch offers
//! is taken through such an acquire run, so its keys are recorded the
//! same way, under the offer's id as writer.
//!
//! A title a branch shares here is a node holding of an edition, so its
//! files are that edition's like any other.

use sea_orm::sea_query::{Expr, OnConflict, Query};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
};

use super::keyset::read_keyset;
use super::personal_merge::CopyTimelineCut;
use super::{now_str, LibraryStore};
use crate::column_read::SelectColumnExt;
use crate::entities::{
    accounts, edition_acquisitions, edition_file_streams, edition_files, editions, holdings,
    store_listings,
};
use crate::store_support::batch;
use crate::error::{LibraryError, Result};
use crate::models::AcquireStatus;
use crate::playing_order::{sort_in_playing_order, PlayingPosition};

/// An audio file that was never probed, from
/// [`LibraryStore::unprobed_audio_files`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnprobedFile {
    /// Output destination id.
    pub destination: String,
    /// Storage key on that destination.
    pub storage_key: String,
    /// The edition the file belongs to.
    pub owner: FileOwner,
    /// When the file at the key was last written (RFC 3339). A probe is
    /// stored only while the row still carries this stamp, so a probe of
    /// a file an acquire replaced meanwhile describes nothing.
    pub written_at: String,
}

/// Whether an audio file of an edition recorded with no library copy
/// (a host upload's, or a destination sync's) holds its key against a copy
/// ([`LibraryStore::key_held_by_another_copy`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlabelledAudio {
    /// A copy may write over it: an acquire's main output replaces the
    /// edition's earlier file at its own key.
    Replaceable,
    /// No copy may write over it: a convert adds a copy beside the files
    /// the edition has and never replaces one.
    Guarded,
}

/// What already holds a key a copy is about to write
/// ([`LibraryStore::key_held_by_another_copy`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyHolder {
    /// Another library copy's file.
    Copy(bookclerk_config::OutputCopy),
    /// An audio file of the edition recorded with no copy.
    Unlabelled,
}

impl std::fmt::Display for CopyHolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Copy(copy) => write!(f, "the {copy} copy's file"),
            Self::Unlabelled => f.write_str("an audio file of the edition with no copy named"),
        }
    }
}

/// The `writer` of a key an acquire on this node wrote without a run of
/// its own (a branch's import of its owner's title), and the prefix of
/// every acquire run's own writer ([`AcquireWriter`]).
pub const ACQUIRE_WRITER: &str = "acquire";

/// The `writer` one acquire run records its keys under:
/// `acquire:<32 hex>`, unique to the run, or for the run that takes a
/// branch's catalog offer, the offer's upload id ([`Self::for_offer`]).
///
/// Each run has its own, so a write that fails can release exactly the
/// record this run made for it ([`LibraryStore::release_run_edition_file`])
/// and never a concurrent run's record of the same key: one offer is taken
/// by one run at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcquireWriter(String);

impl AcquireWriter {
    /// A writer no other run has.
    #[must_use]
    pub fn for_run() -> Self {
        Self(format!(
            "{ACQUIRE_WRITER}:{}",
            uuid::Uuid::new_v4().simple()
        ))
    }

    /// The writer of the files a branch's catalog offer delivered: the
    /// offer's upload id, so the files stay known as that branch's
    /// delivery (a branch that leaves may have them forgotten in bulk, and
    /// another branch sharing the edition may adopt them).
    #[must_use]
    pub fn for_offer(upload_id: &str) -> Self {
        Self(upload_id.to_string())
    }

    /// The stored `writer` value.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// True when `writer` is an acquire's: [`ACQUIRE_WRITER`] or a run's
    /// own writer.
    #[must_use]
    pub fn is_acquire(writer: &str) -> bool {
        writer == ACQUIRE_WRITER
            || writer
                .strip_prefix(ACQUIRE_WRITER)
                .and_then(|rest| rest.strip_prefix(':'))
                .is_some_and(|run| !run.is_empty())
    }
}

/// What recording a key an acquire run is about to write did
/// ([`LibraryStore::record_run_edition_file`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordedFile {
    /// The key was unrecorded: this run's record is new, and is this
    /// run's to release when its write fails.
    New,
    /// The key was already the owner's (or a stale holder's) and is now
    /// recorded for this run: the earlier file may still be there, so a
    /// failed write leaves the record.
    TakenOver,
    /// Another live edition holds the key; nothing changed.
    Refused,
}

/// Who a recorded file key belongs to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileOwner {
    /// An edition (`editions.id`): every holding of it shares the file.
    Edition(String),
}

impl FileOwner {
    /// The stored `owner_kind`.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Edition(_) => "edition",
        }
    }

    /// The stored `owner_id`.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Edition(id) => id,
        }
    }

    /// The owner a stored row names; `None` for an unknown `owner_kind`.
    pub(super) fn from_row(kind: &str, id: String) -> Option<Self> {
        match kind {
            "edition" => Some(Self::Edition(id)),
            _ => None,
        }
    }
}

/// What a recorded file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileRole {
    /// The edition's primary audio file.
    Audio,
    /// Another audio file of the edition: a part or a chapter file.
    Part,
    /// A chapter file of a title split by chapter.
    Chapter,
    /// The companion PDF.
    Pdf,
    /// Cover art.
    Cover,
    /// Any other file beside the audio (`.cue`, chapter JSON, metadata).
    Sidecar,
    /// A transcript or lyrics file.
    Transcript,
    /// An EPUB.
    Epub,
}

impl FileRole {
    /// Every role, in stored order (the `edition_files.role` CHECK list).
    pub const ALL: [Self; 8] = [
        Self::Audio,
        Self::Part,
        Self::Chapter,
        Self::Pdf,
        Self::Cover,
        Self::Sidecar,
        Self::Transcript,
        Self::Epub,
    ];

    /// The stored spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Part => "part",
            Self::Chapter => "chapter",
            Self::Pdf => "pdf",
            Self::Cover => "cover",
            Self::Sidecar => "sidecar",
            Self::Transcript => "transcript",
            Self::Epub => "epub",
        }
    }

    /// The role a stored spelling names; [`Self::Sidecar`] for an unknown
    /// one, the role that gates nothing.
    #[must_use]
    pub fn parse(stored: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|role| role.as_str() == stored)
            .unwrap_or(Self::Sidecar)
    }

    /// The role of the file at `key`, from its extension.
    ///
    /// # Arguments
    ///
    /// * `key` - The storage key.
    /// * `primary` - The edition's primary audio key, when known: another
    ///   audio file is then a [`Self::Part`]. Without it every audio file
    ///   is [`Self::Audio`].
    #[must_use]
    pub fn for_key(key: &str, primary: Option<&str>) -> Self {
        let name = key.rsplit('/').next().unwrap_or(key);
        let ext = name
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "m4b" | "m4a" | "mp3" | "mp4" | "aac" | "flac" | "ogg" | "oga" | "opus" | "wav"
            | "mka" | "mkv" | "webm" => {
                match primary {
                    Some(primary) if primary != key => Self::Part,
                    _ => Self::Audio,
                }
            }
            "pdf" => Self::Pdf,
            "epub" => Self::Epub,
            "jpg" | "jpeg" | "png" | "webp" | "gif" => Self::Cover,
            "vtt" | "srt" | "lrc" => Self::Transcript,
            _ => Self::Sidecar,
        }
    }
}

/// The branch a stored copy came from.
///
/// A file a branch sends is checked for size and format, but that it is
/// the book is the branch's word, so the library keeps whose word it was.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CopySupplier {
    /// The branch (`nodes.node_id`).
    pub node_id: String,
    /// The user (`users.id`) who owned the branch when it sent the copy.
    pub user_id: Option<i64>,
}

/// Where the audio of a stored copy came from, as its primary audio's row
/// records it ([`LibraryStore::set_written_file_origin`]). The default says
/// nothing: an unknown cut, and a copy no branch sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileOrigin {
    /// How much of the store's timeline the copy leaves out; `None` when
    /// unknown.
    pub cut: Option<CopyTimelineCut>,
    /// The branch that sent the copy, or the copy this one was made from;
    /// `None` for one this node downloaded.
    pub supplier: Option<CopySupplier>,
}

impl FileOrigin {
    /// The origin a stored row holds.
    pub(super) fn of_row(file: edition_files::Model) -> Self {
        Self {
            cut: CopyTimelineCut::from_stored(file.lead_in_cut_ms, file.tail_cut_ms),
            supplier: file.supplied_by_node.map(|node_id| CopySupplier {
                node_id,
                user_id: file.supplied_by_user,
            }),
        }
    }
}

impl From<Option<CopyTimelineCut>> for FileOrigin {
    fn from(cut: Option<CopyTimelineCut>) -> Self {
        Self {
            cut,
            supplier: None,
        }
    }
}

/// Who holds a recorded file key, and what the file is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionFile {
    /// The edition (or branch title) the file belongs to.
    pub owner: FileOwner,
    /// The host upload id that claimed the key last, or an acquire's
    /// writer ([`AcquireWriter`]).
    pub writer: String,
    /// What the file is.
    pub role: FileRole,
    /// Lowercase hex SHA-256 of the content, when known (host uploads).
    pub sha256: Option<String>,
}

/// What a probe found in one stored audio file, and where the copy came
/// from (`edition_files`).
///
/// The same values decide which of two copies of one edition is kept
/// ([`FileProbe::is_better_than`]), wherever the comparison runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileProbe {
    /// Media type of the file (`audio/mp4`, `audio/mpeg`, `audio/flac`).
    pub content_type: String,
    /// Average audio bitrate in kilobits per second; `None` when the file
    /// states no running time to divide its size by.
    pub bitrate_kbps: Option<u32>,
    /// True for a lossless encoding (FLAC, ALAC).
    pub lossless: bool,
    /// Plain id of the storefront the copy was downloaded from, when known.
    pub source_store: Option<String>,
}

impl FileProbe {
    /// Longest media type a probe may carry, in bytes.
    pub const MAX_CONTENT_TYPE_BYTES: usize = 64;

    /// Highest bitrate a probe may carry, in kilobits per second: above any
    /// audiobook encoding, so a forged value cannot win by size alone.
    pub const MAX_BITRATE_KBPS: u32 = 20_000;

    /// True when a copy with this probe should replace one with `other`
    /// (library data model ADR, section 3): a lossless copy beats a lossy
    /// one, and within the same kind the higher bitrate wins. A copy whose
    /// bitrate is unknown never replaces one whose bitrate is known, and
    /// equal copies do not replace each other.
    #[must_use]
    pub fn is_better_than(&self, other: &Self) -> bool {
        if self.lossless != other.lossless {
            return self.lossless;
        }
        match (self.bitrate_kbps, other.bitrate_kbps) {
            (Some(mine), Some(theirs)) => mine > theirs,
            (Some(_), None) => true,
            (None, Some(_) | None) => false,
        }
    }

    /// True when the values are ones an honest probe can produce: a short
    /// media type of visible ASCII, a bitrate within
    /// [`Self::MAX_BITRATE_KBPS`], and a storefront that is a store's plain
    /// id (lowercase letters, digits, `_`, `-` and `.`, as node frames name
    /// stores).
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        let type_ok = !self.content_type.is_empty()
            && self.content_type.len() <= Self::MAX_CONTENT_TYPE_BYTES
            && self.content_type.bytes().all(|b| b.is_ascii_graphic());
        let store_ok = self.source_store.as_deref().is_none_or(|store| {
            !store.is_empty()
                && store.len() <= Self::MAX_CONTENT_TYPE_BYTES
                && store
                    .bytes()
                    .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'))
        });
        type_ok
            && store_ok
            && self
                .bitrate_kbps
                .is_none_or(|kbps| kbps > 0 && kbps <= Self::MAX_BITRATE_KBPS)
    }
}

/// What a probe found about one audio stream of a stored file, besides
/// the file's [`FileProbe`] (`edition_file_streams`): which language it
/// reads in, what it is to a listener, its encoding and the running time a
/// player sees.
///
/// A file can carry several streams (languages, a commentary, a second
/// quality) and every one is kept (`docs/adr/audio-streams.md`). Each value
/// is `None` when the file's headers do not state it; nothing is decoded
/// to find them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioStream {
    /// The container's own id for the stream (an MP4 track id, an Ogg
    /// serial; 0 for a container with one stream).
    pub track_ref: u32,
    /// Normalized primary language code (`en`, `es`); `None` when the file
    /// does not say.
    pub language: Option<String>,
    /// The stream's own title, when the container names one.
    pub name: Option<String>,
    /// What the stream is to a listener.
    pub role: bookclerk_tags::StreamRole,
    /// True for the one stream a player without a track picker plays.
    pub is_default: bool,
    /// MP4 alternate group: streams in one group are alternatives.
    pub alt_group: Option<u16>,
    /// The audio encoding.
    pub codec: Option<bookclerk_tags::AudioCodec>,
    /// Channels, sample rate and, for AAC, the profile.
    pub format: bookclerk_tags::AudioFormat,
    /// The stream's own average bitrate in kilobits per second, when the
    /// container states it.
    pub bitrate_kbps: Option<u32>,
    /// The playable running time in milliseconds, as the container states
    /// it after edit lists and encoder priming; never zero
    /// ([`Self::is_well_formed`]).
    pub duration_ms: Option<u64>,
    /// The expression (`expressions.id`) the stream reads, as the library
    /// linked it when it stored the probe: `None` for an extra (a
    /// commentary or a description) and for a stream not linked yet. A
    /// probe's own value is ignored: the library decides it from the
    /// edition and the stream's language (`docs/adr/audio-streams.md`).
    pub expression_id: Option<String>,
}

impl AudioStream {
    /// The stream a tag record describes, with its language normalized to
    /// the primary code the library compares (`eng`, `en-US` -> `en`).
    ///
    /// # Returns
    ///
    /// `None` when the container's id for the stream does not fit the
    /// column (no reader produces one above `u32::MAX`).
    #[must_use]
    pub fn from_tags(stream: &bookclerk_tags::AudioStream) -> Option<Self> {
        Some(Self {
            track_ref: u32::try_from(stream.track_ref).ok()?,
            language: stream
                .language
                .as_deref()
                .and_then(bookclerk_resolve::normalize_language),
            name: stream.name.clone(),
            role: stream.role,
            is_default: stream.is_default,
            alt_group: stream.alt_group,
            codec: stream.codec,
            format: stream.format,
            bitrate_kbps: stream.bitrate_kbps,
            // An empty track states a zero running time; read it as none,
            // as the file's probe does.
            duration_ms: stream
                .duration
                .map(|duration| duration.ms)
                .filter(|&ms| ms > 0),
            expression_id: None,
        })
    }

    /// Every stream of a tag record, in its order, as
    /// [`Self::from_tags`] reads each; a stream whose id does not fit is
    /// left out.
    ///
    /// # Arguments
    ///
    /// * `streams` - The record's streams.
    /// * `playable_ms` - The file's playable running time (after edit
    ///   lists and encoder priming). The only stream of a file takes it
    ///   when known, since it is what a player of the file sees; in a file
    ///   with several, which may differ in length, each keeps its own, and
    ///   one that states none stays unknown rather than borrow another's.
    #[must_use]
    pub fn all_from_tags(
        streams: &[bookclerk_tags::AudioStream],
        playable_ms: Option<u64>,
    ) -> Vec<Self> {
        let only = streams.len() == 1;
        streams
            .iter()
            .filter_map(Self::from_tags)
            .map(|mut stream| {
                if only && playable_ms.is_some() {
                    stream.duration_ms = playable_ms;
                }
                stream
            })
            .collect()
    }

    /// True when every stated value is in range: channels and a sample
    /// rate above zero and within the tag reader's limits, an AAC profile
    /// only on AAC, a running time above zero that a database integer
    /// holds and [`bookclerk_tags::MAX_DURATION_MS`] allows, a bitrate
    /// within [`bookclerk_tags::MAX_STREAM_BITRATE_KBPS`], a short
    /// lowercase language code, a short name without NUL and an alternate
    /// group above zero.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        let format = self.format;
        let language_ok = self.language.as_deref().is_none_or(|code| {
            !code.is_empty()
                && code.len() <= bookclerk_tags::MAX_LANGUAGE_BYTES
                && code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
        let name_ok = self.name.as_deref().is_none_or(|name| {
            !name.is_empty()
                && name.len() <= bookclerk_tags::MAX_STREAM_NAME_BYTES
                && !name.contains('\0')
        });
        format
            .channels
            .is_none_or(|channels| (1..=bookclerk_tags::MAX_CHANNELS).contains(&channels))
            && format
                .sample_rate_hz
                .is_none_or(|rate| (1..=bookclerk_tags::MAX_SAMPLE_RATE_HZ).contains(&rate))
            && (format.aac_profile.is_none() || self.codec == Some(bookclerk_tags::AudioCodec::Aac))
            && self
                .duration_ms
                .is_none_or(|ms| (1..=bookclerk_tags::MAX_DURATION_MS).contains(&ms))
            && self
                .bitrate_kbps
                .is_none_or(|kbps| (1..=bookclerk_tags::MAX_STREAM_BITRATE_KBPS).contains(&kbps))
            && self.alt_group != Some(0)
            && language_ok
            && name_ok
    }

    /// True when `streams` can be one probe's streams: at most
    /// [`bookclerk_tags::MAX_STREAMS`], each well formed, distinct
    /// container ids, and at most one default (a reader takes the first
    /// stream when none is marked).
    #[must_use]
    pub fn are_well_formed(streams: &[Self]) -> bool {
        let defaults = streams.iter().filter(|stream| stream.is_default).count();
        let mut refs: Vec<u32> = streams.iter().map(|stream| stream.track_ref).collect();
        refs.sort_unstable();
        refs.dedup();
        streams.len() <= bookclerk_tags::MAX_STREAMS
            && refs.len() == streams.len()
            && defaults <= 1
            && streams.iter().all(Self::is_well_formed)
    }
}

/// One audio file of an edition as [`LibraryStore::edition_audio_files`]
/// reads it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbedAudioFile {
    /// Output destination id (`local`, `s3`).
    pub destination: String,
    /// Storage key on that destination.
    pub storage_key: String,
    /// Primary audio, a part or a chapter file.
    pub role: FileRole,
    /// The library copy (`output.copies`) the file belongs to; `None` for
    /// an upload or a copy this build cannot read.
    pub copy: Option<bookclerk_config::OutputCopy>,
    /// The language a copy made once per language wrote the file in
    /// (normalized, `en`; `und` for a stream that names none), when the
    /// delivery had a stream per language; `None` otherwise.
    pub copy_language: Option<String>,
    /// What the last probe found; `None` until the file has been probed.
    pub probe: Option<FileProbe>,
    /// The audio streams the last probe found, in container order; empty
    /// until the file has been probed, or when the probe found none it
    /// could describe.
    pub streams: Vec<AudioStream>,
    /// Where the file plays among the files its writer wrote on the
    /// destination, when recorded.
    pub position: Option<PlayingPosition>,
}

impl ProbedAudioFile {
    /// The stream a player without a track picker plays: the one marked
    /// default, else the first.
    #[must_use]
    pub fn default_stream(&self) -> Option<&AudioStream> {
        self.streams
            .iter()
            .find(|stream| stream.is_default)
            .or_else(|| self.streams.first())
    }

    /// The running time a player sees, from the default stream; `None`
    /// when no probe stated it.
    #[must_use]
    pub fn duration_ms(&self) -> Option<u64> {
        self.default_stream().and_then(|stream| stream.duration_ms)
    }

    /// The stream reading in `language` (a normalized primary code): the
    /// default one when it is a reading in that language, else the first
    /// such reading, else the default (also when no stream reads in it);
    /// `None` only for a file with no streams.
    #[must_use]
    pub fn stream_in(&self, language: Option<&str>) -> Option<&AudioStream> {
        let default = self.default_stream()?;
        let Some(language) = language else {
            return Some(default);
        };
        if default.role.is_reading() && default.language.as_deref() == Some(language) {
            return Some(default);
        }
        Some(
            self.streams
                .iter()
                .find(|stream| stream.role.is_reading() && stream.language.as_deref() == Some(language))
                .unwrap_or(default),
        )
    }
}

/// The audio files among `files` that are another language's recording
/// of their copy, not parts of it. An MP3 or Opus copy of a delivery with
/// a stream per language is stored once per language, and each file's row
/// records the language it was written in (`copy_language`). Within one
/// destination and copy, a file recorded in another language than the
/// copy's reference file is left out of the copy's playing order and the
/// files it offers. The reference is the copy's primary audio
/// ([`FileRole::Audio`]), or for a copy split by chapter (none), the
/// chapter file that plays first. Nothing is read from names or tags, so a
/// chapter-split copy kept as delivered, whose parts are tagged in
/// different languages, stays one copy of parts.
///
/// # Returns
///
/// The `(destination, storage key)` of each such file; empty when no copy
/// was written once per language.
#[must_use]
pub fn other_language_files(
    files: &[ProbedAudioFile],
) -> std::collections::HashSet<(String, String)> {
    let audio = |file: &&ProbedAudioFile| {
        matches!(file.role, FileRole::Audio | FileRole::Part | FileRole::Chapter)
            && file.copy.is_some()
    };
    let mut groups: std::collections::BTreeMap<_, Vec<&ProbedAudioFile>> =
        std::collections::BTreeMap::new();
    for file in files.iter().filter(audio) {
        groups
            .entry((file.destination.as_str(), file.copy.as_ref().map(ToString::to_string)))
            .or_default()
            .push(file);
    }
    let mut others = std::collections::HashSet::new();
    for group in groups.values() {
        let mut primaries = group.iter().filter(|file| file.role == FileRole::Audio);
        let reference = match (primaries.next(), primaries.next()) {
            (Some(primary), None) => Some(*primary),
            (Some(_), Some(_)) => None,
            (None, _) => {
                let mut chapters: Vec<&ProbedAudioFile> = group
                    .iter()
                    .copied()
                    .filter(|file| file.role == FileRole::Chapter)
                    .collect();
                sort_audio_files(&mut chapters);
                chapters.first().copied()
            }
        };
        let Some(language) = reference.and_then(|file| file.copy_language.as_deref()) else {
            continue;
        };
        others.extend(
            group
                .iter()
                .filter(|file| {
                    file.copy_language
                        .as_deref()
                        .is_some_and(|other| !other.eq_ignore_ascii_case(language))
                })
                .map(|file| (file.destination.clone(), file.storage_key.clone())),
        );
    }
    others
}

/// Puts the audio files of one copy on one destination in playing order
/// ([`crate::sort_in_playing_order`]).
pub fn sort_audio_files(files: &mut [&ProbedAudioFile]) {
    sort_in_playing_order(files, |file| file.position, |file| &file.storage_key);
}

/// Stream rows grouped by the file and probe that wrote them:
/// `(destination, storage key, probed_at)` to the rows in stream order.
type StreamsByProbe =
    std::collections::HashMap<(String, String, String), Vec<edition_file_streams::Model>>;

impl ProbedAudioFile {
    /// The file of a row whose stream rows were not read.
    pub(super) fn without_streams(row: edition_files::Model) -> Self {
        probed_audio_file(row, &mut StreamsByProbe::new())
    }
}

/// The row of an audio file read back into a [`ProbedAudioFile`], with the
/// stream rows its current probe wrote. Stored values this build cannot
/// read (an unknown codec name, a negative count) read as unknown.
fn probed_audio_file(row: edition_files::Model, streams: &mut StreamsByProbe) -> ProbedAudioFile {
    let probe = row.probed_at.as_ref().and_then(|_| {
        Some(FileProbe {
            content_type: row.content_type.clone()?,
            bitrate_kbps: row.bitrate_kbps.and_then(|kbps| u32::try_from(kbps).ok()),
            lossless: row.lossless != 0,
            source_store: row.source_store.clone(),
        })
    });
    let mine = row
        .probed_at
        .as_ref()
        .and_then(|stamp| {
            streams.remove(&(
                row.destination.clone(),
                row.storage_key.clone(),
                stamp.clone(),
            ))
        })
        .unwrap_or_default();
    ProbedAudioFile {
        copy_language: row
            .copy_language
            .clone()
            .filter(|_| row.copy_format.is_some()),
        copy: row.copy_format.as_deref().and_then(|format| {
            Some(bookclerk_config::OutputCopy {
                format: bookclerk_config::CopyFormat::parse(format)?,
                quality: bookclerk_config::CopyQuality::parse(row.copy_quality.as_deref()?)?,
            })
        }),
        role: FileRole::parse(&row.role),
        destination: row.destination,
        storage_key: row.storage_key,
        position: PlayingPosition::from_stored(row.play_order),
        probe,
        streams: mine.into_iter().map(stored_stream).collect(),
    }
}

/// One `edition_file_streams` row read back into an [`AudioStream`].
fn stored_stream(row: edition_file_streams::Model) -> AudioStream {
    AudioStream {
        track_ref: u32::try_from(row.track_ref).unwrap_or_default(),
        language: row.language,
        name: row.name,
        role: bookclerk_tags::StreamRole::parse(&row.role).unwrap_or_default(),
        is_default: row.is_default != 0,
        alt_group: row
            .alt_group
            .and_then(|group| u16::try_from(group).ok())
            .filter(|&group| group > 0),
        codec: row
            .codec
            .as_deref()
            .and_then(bookclerk_tags::AudioCodec::parse),
        format: bookclerk_tags::AudioFormat {
            channels: row
                .channels
                .and_then(|channels| u8::try_from(channels).ok()),
            sample_rate_hz: row.sample_rate_hz.and_then(|rate| u32::try_from(rate).ok()),
            aac_profile: row
                .aac_profile
                .as_deref()
                .and_then(bookclerk_tags::AacProfile::parse),
        },
        bitrate_kbps: row
            .bitrate_kbps
            .and_then(|kbps| u32::try_from(kbps).ok())
            .filter(|&kbps| kbps > 0),
        duration_ms: row
            .duration_ms
            .and_then(|ms| u64::try_from(ms).ok())
            .filter(|&ms| ms > 0),
        expression_id: row.expression_id,
    }
}

/// How long after its key was recorded a file write still marked unfinished
/// (`write_complete = 0`) is taken as over: longer than any write lasts.
///
/// A finished write clears the mark itself, best effort, and a crashed
/// acquire never does; past this age the probe walk reads the file and
/// completes the row (#1620).
const STALE_WRITE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// The `written_at` before which an unfinished write is over
/// ([`STALE_WRITE`]).
pub(super) fn stale_write_before() -> String {
    chrono::Duration::from_std(STALE_WRITE)
        .ok()
        .and_then(|age| chrono::Utc::now().checked_sub_signed(age))
        .map(|before| before.to_rfc3339())
        .unwrap_or_default()
}

/// Which row a probe may be written on: what, besides the destination and
/// key, the row must still say when the probe's batch runs.
enum ProbeHolder<'a> {
    /// The row still names this owner.
    Owner(&'a FileOwner),
    /// The row still names this owner and the write that recorded it; the
    /// probe marks it write-complete.
    Written(&'a FileOwner, &'a AcquireWriter),
    /// The row is still the unprobed file the backfill walk read, whose
    /// write finished or is over ([`STALE_WRITE`]); the probe marks it
    /// write-complete.
    Backfill(&'a UnprobedFile),
}

impl ProbeHolder<'_> {
    /// The `WHERE` terms beyond destination and key, and their values.
    fn condition(&self) -> (&'static str, Vec<bookclerk_plugin_abi::DbValue>) {
        match self {
            Self::Owner(owner) => (
                "owner_kind = ? AND owner_id = ?",
                vec![batch::text(owner.kind()), batch::text(owner.id())],
            ),
            Self::Written(owner, writer) => (
                "owner_kind = ? AND owner_id = ? AND writer = ?",
                vec![
                    batch::text(owner.kind()),
                    batch::text(owner.id()),
                    batch::text(writer.as_str()),
                ],
            ),
            Self::Backfill(file) => (
                "owner_kind = ? AND owner_id = ? AND written_at = ? \
                 AND (write_complete = 1 OR written_at < ?) AND probed_at IS NULL",
                vec![
                    batch::text(file.owner.kind()),
                    batch::text(file.owner.id()),
                    batch::text(&file.written_at),
                    batch::text(&stale_write_before()),
                ],
            ),
        }
    }

    /// The owner the row must still name.
    fn owner(&self) -> &FileOwner {
        match self {
            Self::Owner(owner) | Self::Written(owner, _) => owner,
            Self::Backfill(file) => &file.owner,
        }
    }

    /// True when the probe marks the row write-complete.
    fn completes(&self) -> bool {
        match self {
            Self::Written(..) | Self::Backfill(_) => true,
            Self::Owner(_) => false,
        }
    }
}

/// An edition's acquire state (`edition_acquisitions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionAcquisition {
    /// The edition id.
    pub edition_id: String,
    /// Where the edition's acquire stands; a status this build does not
    /// know reads as [`AcquireStatus::NotAcquired`].
    pub status: AcquireStatus,
    /// Primary destination key of the edition's audio once acquired.
    pub storage_key: Option<String>,
    /// Last acquire failure message.
    pub error_message: Option<String>,
    /// The account holding (`holdings.id`) whose title's write set the
    /// state.
    pub holding_id: String,
    /// RFC 3339 time of that write.
    pub updated_at: String,
    /// Where the edition's companion PDF acquire stands; a status this
    /// build does not know reads as [`AcquireStatus::NotAcquired`].
    pub pdf_status: AcquireStatus,
    /// Destination key of the companion PDF once acquired.
    pub pdf_storage_key: Option<String>,
    /// The account holding (`holdings.id`) whose title's write set the PDF
    /// state; `None` until a PDF write happens.
    pub pdf_holding_id: Option<String>,
}

impl From<edition_acquisitions::Model> for EditionAcquisition {
    fn from(row: edition_acquisitions::Model) -> Self {
        Self {
            status: AcquireStatus::parse(&row.status).unwrap_or_default(),
            edition_id: row.edition_id,
            storage_key: row.storage_key,
            error_message: row.error_message,
            holding_id: row.holding_id,
            updated_at: row.updated_at,
            pdf_status: AcquireStatus::parse(&row.pdf_status).unwrap_or_default(),
            pdf_storage_key: row.pdf_storage_key,
            pdf_holding_id: row.pdf_holding_id,
        }
    }
}

/// The edition a library title sells and the account holding it is held
/// by: the key its acquire writes are recorded under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleHolding {
    /// The edition the title's listing sells.
    pub edition_id: String,
    /// The account's holding of that listing (`holdings.id`).
    pub holding_id: String,
}

/// A row read back into an [`EditionFile`]; `None` for a row whose
/// `owner_kind` this build does not know, which holds its key against
/// every claim.
fn edition_file(row: edition_files::Model) -> Option<EditionFile> {
    Some(EditionFile {
        owner: FileOwner::from_row(&row.owner_kind, row.owner_id)?,
        writer: row.writer,
        role: FileRole::parse(&row.role),
        sha256: row.sha256,
    })
}

impl LibraryStore {
    /// An edition's acquire state; `None` when no title of it was ever
    /// queued or acquired.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn edition_acquisition(
        &self,
        edition_id: &str,
    ) -> Result<Option<EditionAcquisition>> {
        Ok(
            edition_acquisitions::Entity::find_by_id(edition_id.to_string())
                .one(self.db())
                .await
                .map_err(LibraryError::Orm)?
                .map(EditionAcquisition::from),
        )
    }

    /// The edition holding `holding_id` (`holdings.id`) holds: the one its
    /// listing sells; `None` when the holding or its listing is gone.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub async fn edition_of_holding(&self, holding_id: &str) -> Result<Option<String>> {
        Ok(self
            .file_owner_of_holding(holding_id)
            .await?
            .map(|FileOwner::Edition(edition_id)| edition_id))
    }

    /// The file owner of a node holding (`holdings.id`, a title a branch
    /// shares here): the edition its listing sells.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub async fn file_owner_of_holding(&self, holding_id: &str) -> Result<Option<FileOwner>> {
        let Some(holding) = super::holdings::find_holdings()
            .filter(holdings::Column::Id.eq(holding_id))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        Ok(store_listings::Entity::find_by_id(holding.listing_id)
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .map(|listing| FileOwner::Edition(listing.edition_id)))
    }

    /// Records that `owner` writes `key` on `destination` (an acquire run
    /// on this node, just before the write).
    ///
    /// The record is taken when the key is unrecorded, already `owner`'s,
    /// or held by an owner no longer live (a removed edition, or a title a
    /// branch shares here, whose keys an acquire on this node takes over).
    /// Another live edition's key is refused, changing nothing: two
    /// editions whose short ids collide can plan one chapter or sidecar
    /// name the audio-name check does not see, and the write must not
    /// replace that edition's file. Each record is one conditional write,
    /// so of two acquires racing for one key only one wins.
    ///
    /// # Returns
    ///
    /// `true` when the key is now `owner`'s; `false` when another live
    /// edition holds it.
    ///
    /// # Errors
    ///
    /// Returns an error when a write fails.
    pub async fn record_edition_file(
        &self,
        destination: &str,
        key: &str,
        owner: &FileOwner,
        role: FileRole,
    ) -> Result<bool> {
        self.record_edition_copy_file(destination, key, owner, role, None)
            .await
    }

    /// [`Self::record_edition_file`] for an audio file whose place among
    /// the title's files on `destination` is known (`position`, `None` when
    /// it is not): the row keeps it ([`ProbedAudioFile::position`]).
    ///
    /// # Returns
    ///
    /// `true` when the key is now `owner`'s; `false` when another live
    /// edition holds it.
    ///
    /// # Errors
    ///
    /// Returns an error when a write fails.
    pub async fn record_placed_edition_file(
        &self,
        destination: &str,
        key: &str,
        owner: &FileOwner,
        role: FileRole,
        position: Option<PlayingPosition>,
    ) -> Result<bool> {
        let recorded = self
            .record_file_as(
                destination,
                key,
                owner,
                role,
                None,
                None,
                position,
                ACQUIRE_WRITER,
                true,
            )
            .await?;
        Ok(recorded != RecordedFile::Refused)
    }

    /// [`Self::record_edition_file`] for a file of one library copy
    /// (`output.copies`): the row also names the copy's format and quality,
    /// or none when `copy` is `None`.
    ///
    /// # Returns
    ///
    /// `true` when the key is now `owner`'s; `false` when another live
    /// edition holds it.
    ///
    /// # Errors
    ///
    /// Returns an error when a write fails.
    pub async fn record_edition_copy_file(
        &self,
        destination: &str,
        key: &str,
        owner: &FileOwner,
        role: FileRole,
        copy: Option<&bookclerk_config::OutputCopy>,
    ) -> Result<bool> {
        let recorded = self
            .record_file_as(
                destination,
                key,
                owner,
                role,
                copy,
                None,
                None,
                ACQUIRE_WRITER,
                true,
            )
            .await?;
        Ok(recorded != RecordedFile::Refused)
    }

    /// [`Self::record_edition_copy_file`] for one acquire run, recorded
    /// under the run's own `writer`. `language` is the language a copy
    /// made once per language writes the file in (normalized, `en`), when
    /// the delivery had a stream per language; it is kept only with a
    /// `copy` ([`ProbedAudioFile::copy_language`]). A new row takes it at
    /// once; a row taken over keeps its earlier language until the write
    /// lands ([`Self::set_written_file_language`]). `position` is where an
    /// audio file plays among those the run writes on `destination`.
    ///
    /// # Returns
    ///
    /// Whether the record is new (the run's to release when its write
    /// fails, [`Self::release_run_edition_file`]), taken over from the
    /// owner's earlier record, or refused because another live edition
    /// holds the key.
    ///
    /// # Errors
    ///
    /// Returns an error when a write fails.
    #[allow(clippy::too_many_arguments)]
    pub async fn record_run_edition_file(
        &self,
        destination: &str,
        key: &str,
        owner: &FileOwner,
        role: FileRole,
        copy: Option<&bookclerk_config::OutputCopy>,
        language: Option<&str>,
        position: Option<PlayingPosition>,
        writer: &AcquireWriter,
    ) -> Result<RecordedFile> {
        // Audio is recorded ahead of the write: incomplete until the
        // acquire's probe step (or its clear) runs after the bytes are on
        // the destination. Other roles are never probed, so nothing waits
        // on them.
        let probed = match role {
            FileRole::Audio | FileRole::Part | FileRole::Chapter => true,
            FileRole::Pdf
            | FileRole::Cover
            | FileRole::Sidecar
            | FileRole::Transcript
            | FileRole::Epub => false,
        };
        self.record_file_as(
            destination,
            key,
            owner,
            role,
            copy,
            language,
            position,
            writer.as_str(),
            !probed,
        )
        .await
    }

    /// Releases the record an acquire run made of `key` on `destination`
    /// ([`RecordedFile::New`]) after its write failed, so the key is free
    /// again for a host upload of the same title.
    ///
    /// Only a record still naming `writer` goes: a concurrent run or an
    /// upload that recorded the key since keeps its record.
    ///
    /// # Returns
    ///
    /// `true` when the record was removed.
    ///
    /// # Errors
    ///
    /// Returns an error when the delete fails.
    pub async fn release_run_edition_file(
        &self,
        destination: &str,
        key: &str,
        writer: &AcquireWriter,
    ) -> Result<bool> {
        let removed = edition_files::Entity::delete_many()
            .filter(edition_files::Column::Destination.eq(destination))
            .filter(edition_files::Column::StorageKey.eq(key))
            .filter(edition_files::Column::Writer.eq(writer.as_str()))
            .exec(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(removed.rows_affected > 0)
    }

    /// Records `key` for `owner` under `writer`, as
    /// [`Self::record_run_edition_file`] describes. `complete` says whether
    /// the bytes are already on the destination (false for a record made
    /// ahead of the write).
    #[allow(clippy::too_many_arguments)]
    async fn record_file_as(
        &self,
        destination: &str,
        key: &str,
        owner: &FileOwner,
        role: FileRole,
        copy: Option<&bookclerk_config::OutputCopy>,
        language: Option<&str>,
        position: Option<PlayingPosition>,
        writer: &str,
        complete: bool,
    ) -> Result<RecordedFile> {
        let now = now_str();
        let complete = i64::from(complete);
        let play_order = position.map(PlayingPosition::to_stored);
        let copy_format = copy.map(|copy| copy.format.as_str().to_string());
        let copy_quality = copy.map(|copy| copy.quality.to_string());
        // A language names one copy's recording: a file of no copy has none.
        // A take-over by a copy keeps the row's language until its write
        // lands (`Self::set_written_file_language`): a failed write leaves
        // the earlier bytes, in their language.
        let copy_language = copy
            .and(language)
            .map(|language| language.trim().to_ascii_lowercase())
            .filter(|language| !language.is_empty());
        let inserted = edition_files::Entity::insert(edition_files::ActiveModel {
            destination: Set(destination.to_string()),
            storage_key: Set(key.to_string()),
            owner_kind: Set(owner.kind().to_string()),
            owner_id: Set(owner.id().to_string()),
            role: Set(role.as_str().to_string()),
            lossless: Set(0),
            bitrate_kbps: Set(None),
            content_type: Set(None),
            source_store: Set(None),
            probed_at: Set(None),
            sha256: Set(None),
            copy_format: Set(copy_format.clone()),
            copy_quality: Set(copy_quality.clone()),
            copy_language: Set(copy_language.clone()),
            writer: Set(writer.to_string()),
            written_at: Set(now.clone()),
            write_complete: Set(complete),
            // The write that makes the copy records where it came from
            // (`Self::set_written_file_origin`).
            lead_in_cut_ms: Set(None),
            tail_cut_ms: Set(None),
            play_order: Set(play_order),
            supplied_by_node: Set(None),
            supplied_by_user: Set(None),
        })
        .on_conflict(
            OnConflict::columns([
                edition_files::Column::Destination,
                edition_files::Column::StorageKey,
            ])
            .do_nothing()
            .to_owned(),
        )
        .exec_without_returning(self.db())
        .await
        .map_err(LibraryError::Orm)?;
        if inserted > 0 {
            return Ok(RecordedFile::New);
        }
        let live_edition = Condition::all()
            .add(edition_files::Column::OwnerKind.eq("edition"))
            .add(
                edition_files::Column::OwnerId.in_subquery(
                    Query::select()
                        .column(editions::Column::Id)
                        .from(editions::Entity)
                        .to_owned(),
                ),
            );
        let mine = Condition::all()
            .add(edition_files::Column::OwnerKind.eq(owner.kind()))
            .add(edition_files::Column::OwnerId.eq(owner.id()));
        let mut take_over = edition_files::Entity::update_many();
        if complete == 1 {
            // The new bytes are there already, and nothing says what they
            // cut or who sent them. A take-over ahead of its write keeps the
            // earlier origin, as it keeps the language, until the write
            // lands.
            take_over = take_over
                .col_expr(
                    edition_files::Column::LeadInCutMs,
                    Expr::value(Option::<i64>::None),
                )
                .col_expr(
                    edition_files::Column::TailCutMs,
                    Expr::value(Option::<i64>::None),
                )
                .col_expr(
                    edition_files::Column::SuppliedByNode,
                    Expr::value(Option::<String>::None),
                )
                .col_expr(
                    edition_files::Column::SuppliedByUser,
                    Expr::value(Option::<i64>::None),
                );
        }
        if copy.is_none() {
            // A file of no copy has no copy's language: the claim clears
            // it with the copy (the column's check refuses one without).
            take_over = take_over.col_expr(
                edition_files::Column::CopyLanguage,
                Expr::value(Option::<String>::None),
            );
        }
        let recorded = take_over
            .col_expr(edition_files::Column::OwnerKind, Expr::value(owner.kind()))
            .col_expr(edition_files::Column::OwnerId, Expr::value(owner.id()))
            .col_expr(edition_files::Column::Role, Expr::value(role.as_str()))
            .col_expr(edition_files::Column::Lossless, Expr::value(0))
            .col_expr(
                edition_files::Column::BitrateKbps,
                Expr::value(Option::<i64>::None),
            )
            .col_expr(
                edition_files::Column::ContentType,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                edition_files::Column::SourceStore,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                edition_files::Column::ProbedAt,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                edition_files::Column::Sha256,
                Expr::value(Option::<String>::None),
            )
            .col_expr(edition_files::Column::CopyFormat, Expr::value(copy_format))
            .col_expr(
                edition_files::Column::CopyQuality,
                Expr::value(copy_quality),
            )
            .col_expr(edition_files::Column::PlayOrder, Expr::value(play_order))
            .col_expr(edition_files::Column::Writer, Expr::value(writer))
            .col_expr(edition_files::Column::WrittenAt, Expr::value(now))
            .col_expr(edition_files::Column::WriteComplete, Expr::value(complete))
            .filter(edition_files::Column::Destination.eq(destination))
            .filter(edition_files::Column::StorageKey.eq(key))
            .filter(Condition::any().add(mine).add(live_edition.not()))
            .exec(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(if recorded.rows_affected > 0 {
            RecordedFile::TakenOver
        } else {
            RecordedFile::Refused
        })
    }

    /// True when a live edition other than `edition` holds `key` on
    /// `destination`, so writing there would replace that edition's file.
    ///
    /// A key that is unrecorded, recorded for `edition`, or recorded for an
    /// edition no longer in the library is free. With `edition` `None`
    /// (the title has no edition here), any live edition's record counts.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn key_held_by_another_edition(
        &self,
        destination: &str,
        key: &str,
        edition: Option<&str>,
    ) -> Result<bool> {
        let Some(row) =
            edition_files::Entity::find_by_id((destination.to_string(), key.to_string()))
                .one(self.db())
                .await
                .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        // A row of an owner kind this build does not know holds its key
        // against every writer, as it does against every claim.
        if row.owner_kind != "edition" {
            return Ok(true);
        }
        if edition == Some(row.owner_id.as_str()) {
            return Ok(false);
        }
        let live = editions::Entity::find_by_id(row.owner_id)
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(live.is_some())
    }

    /// Which other copy of `owner` already has a file at `key`, on any
    /// destination; `None` when none does.
    ///
    /// The library finds a copy's files by key across destinations, so a
    /// copy written where another copy of the same edition sits would let
    /// it take one copy's file for the other's. The copies in `guarded`
    /// other than `copy` count (the ones the library still makes): a key a
    /// copy the library no longer makes left behind may be written again.
    /// An audio file recorded with no copy (a host upload's, or a
    /// destination sync's) counts only when `unlabelled` is
    /// [`UnlabelledAudio::Guarded`].
    ///
    /// # Arguments
    ///
    /// * `owner` - The edition the files belong to.
    /// * `key` - The storage key about to be written.
    /// * `copy` - The copy about to write it.
    /// * `guarded` - The copies whose files `copy` must not replace.
    /// * `unlabelled` - Whether audio recorded with no copy is guarded too.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn key_held_by_another_copy(
        &self,
        owner: &FileOwner,
        key: &str,
        copy: &bookclerk_config::OutputCopy,
        guarded: &[bookclerk_config::OutputCopy],
        unlabelled: UnlabelledAudio,
    ) -> Result<Option<CopyHolder>> {
        let others: Vec<&bookclerk_config::OutputCopy> =
            guarded.iter().filter(|other| *other != copy).collect();
        let mut holders = Condition::any();
        for other in &others {
            holders = holders.add(
                Condition::all()
                    .add(edition_files::Column::CopyFormat.eq(other.format.as_str()))
                    .add(edition_files::Column::CopyQuality.eq(other.quality.to_string())),
            );
        }
        match unlabelled {
            UnlabelledAudio::Replaceable => {
                if others.is_empty() {
                    return Ok(None);
                }
            }
            UnlabelledAudio::Guarded => {
                holders = holders.add(
                    Condition::all()
                        .add(edition_files::Column::CopyFormat.is_null())
                        .add(edition_files::Column::Role.is_in([
                            FileRole::Audio.as_str(),
                            FileRole::Part.as_str(),
                            FileRole::Chapter.as_str(),
                        ])),
                );
            }
        }
        let Some(row) = edition_files::Entity::find()
            .filter(edition_files::Column::StorageKey.eq(key))
            .filter(edition_files::Column::OwnerKind.eq(owner.kind()))
            .filter(edition_files::Column::OwnerId.eq(owner.id()))
            .filter(holders)
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        if row.copy_format.is_none() {
            return Ok(Some(CopyHolder::Unlabelled));
        }
        Ok(others
            .into_iter()
            .find(|other| {
                row.copy_format.as_deref() == Some(other.format.as_str())
                    && row.copy_quality.as_deref() == Some(other.quality.to_string().as_str())
            })
            .cloned()
            .map(CopyHolder::Copy))
    }

    /// The edition a store's listing sells; `None` while the listing is
    /// not in this library.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The store's PluginKey.
    /// * `marketplace` - The store's marketplace (any case; blank for one).
    /// * `product_id` - The store's product id.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn edition_of_listing(
        &self,
        plugin_key: &str,
        marketplace: &str,
        product_id: &str,
    ) -> Result<Option<String>> {
        let marketplace = bookclerk_resolve::stored_marketplace(marketplace);
        let product_id = bookclerk_resolve::stored_product_id(product_id);
        Ok(store_listings::Entity::find()
            .filter(store_listings::Column::PluginKey.eq(plugin_key))
            .filter(store_listings::Column::Marketplace.eq(marketplace.as_str()))
            .filter(store_listings::Column::ProductId.eq(product_id.as_str()))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .map(|listing| listing.edition_id))
    }

    /// Who holds `key` on `destination`; `None` when it is unrecorded.
    ///
    /// A row naming an owner kind this build does not know reads as held
    /// by an edition no claim matches, so it is never taken over.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn edition_file(&self, destination: &str, key: &str) -> Result<Option<EditionFile>> {
        let row = edition_files::Entity::find_by_id((destination.to_string(), key.to_string()))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(row.map(|row| {
            let writer = row.writer.clone();
            edition_file(row).unwrap_or(EditionFile {
                owner: FileOwner::Edition(String::new()),
                writer,
                role: FileRole::Sidecar,
                sha256: None,
            })
        }))
    }

    /// Records `language` as the language `owner`'s file `key` on
    /// `destination` was written in ([`ProbedAudioFile::copy_language`]),
    /// once the write of a key [`Self::record_run_edition_file`] took over
    /// ([`RecordedFile::TakenOver`]) has landed: the take-over keeps the
    /// earlier language, which stays when the write fails. Only a row
    /// `writer` recorded, of a copy, changes; `None` clears the language.
    ///
    /// # Returns
    ///
    /// `true` when the row was `owner`'s and `writer`'s.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    pub async fn set_written_file_language(
        &self,
        destination: &str,
        key: &str,
        owner: &FileOwner,
        writer: &AcquireWriter,
        language: Option<&str>,
    ) -> Result<bool> {
        let language = language
            .map(|language| language.trim().to_ascii_lowercase())
            .filter(|language| !language.is_empty());
        let updated = edition_files::Entity::update_many()
            .col_expr(edition_files::Column::CopyLanguage, Expr::value(language))
            .filter(edition_files::Column::Destination.eq(destination))
            .filter(edition_files::Column::StorageKey.eq(key))
            .filter(edition_files::Column::OwnerKind.eq(owner.kind()))
            .filter(edition_files::Column::OwnerId.eq(owner.id()))
            .filter(edition_files::Column::Writer.eq(writer.as_str()))
            .filter(edition_files::Column::CopyFormat.is_not_null())
            .exec(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(updated.rows_affected > 0)
    }

    /// Records where the copy whose primary audio `writer` writes at `key`
    /// on `destination` came from: what the store fetch that made it cut
    /// from the store's timeline (`None` when unknown, as for a copy taken
    /// from another library) and the branch that sent it.
    /// [`Self::set_copy_stored`] reads the cut from there, so a copy
    /// recorded again after a failed write still has it.
    ///
    /// # Returns
    ///
    /// `true` when the row was `owner`'s and `writer`'s.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    pub async fn set_written_file_origin(
        &self,
        destination: &str,
        key: &str,
        owner: &FileOwner,
        writer: &AcquireWriter,
        origin: &FileOrigin,
    ) -> Result<bool> {
        let (lead_in_cut, tail_cut) = CopyTimelineCut::to_stored(origin.cut);
        let supplier = origin.supplier.as_ref();
        let updated = edition_files::Entity::update_many()
            .col_expr(edition_files::Column::LeadInCutMs, Expr::value(lead_in_cut))
            .col_expr(edition_files::Column::TailCutMs, Expr::value(tail_cut))
            .col_expr(
                edition_files::Column::SuppliedByNode,
                Expr::value(supplier.map(|supplier| supplier.node_id.clone())),
            )
            .col_expr(
                edition_files::Column::SuppliedByUser,
                Expr::value(supplier.and_then(|supplier| supplier.user_id)),
            )
            .filter(edition_files::Column::Destination.eq(destination))
            .filter(edition_files::Column::StorageKey.eq(key))
            .filter(edition_files::Column::OwnerKind.eq(owner.kind()))
            .filter(edition_files::Column::OwnerId.eq(owner.id()))
            .filter(edition_files::Column::Writer.eq(writer.as_str()))
            .exec(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(updated.rows_affected > 0)
    }

    /// Where the copy whose primary audio is `key` on `destination` came
    /// from ([`Self::set_written_file_origin`]).
    ///
    /// # Returns
    ///
    /// The default when the key has no record.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn file_origin(&self, destination: &str, key: &str) -> Result<FileOrigin> {
        Ok(
            edition_files::Entity::find_by_id((destination.to_owned(), key.to_owned()))
                .one(self.db())
                .await
                .map_err(LibraryError::Orm)?
                .map(FileOrigin::of_row)
                .unwrap_or_default(),
        )
    }

    /// Clears any probe and stream values on `owner`'s row of `key` on
    /// `destination` that `writer` recorded, marks it write-complete and
    /// stamps its `written_at` anew, leaving it for the next `file_probe`
    /// walk.
    ///
    /// An acquire whose own probe of a file it just wrote failed calls this,
    /// as does a write with no local file to probe: a walk on another node
    /// sharing the destination may have stored a probe of the bytes the
    /// write replaced, and only a probe taken after the write may stand.
    /// Only the write that recorded the row completes it: once a later
    /// writer recorded the key, an earlier writer's clear changes nothing,
    /// so it cannot mark a row complete whose bytes are still being written.
    ///
    /// # Returns
    ///
    /// `true` when the row was `owner`'s and `writer`'s.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    pub async fn clear_edition_file_probe(
        &self,
        destination: &str,
        key: &str,
        owner: &FileOwner,
        writer: &AcquireWriter,
    ) -> Result<bool> {
        let updated = edition_files::Entity::update_many()
            .col_expr(edition_files::Column::Lossless, Expr::value(0))
            .col_expr(
                edition_files::Column::BitrateKbps,
                Expr::value(Option::<i64>::None),
            )
            .col_expr(
                edition_files::Column::ContentType,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                edition_files::Column::SourceStore,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                edition_files::Column::ProbedAt,
                Expr::value(Option::<String>::None),
            )
            // A new `written_at`, so a walk that read the row before the
            // clear cannot store its probe of the old bytes after it.
            .col_expr(edition_files::Column::WrittenAt, Expr::value(now_str()))
            // Runs after the write, so the bytes the row names are there.
            .col_expr(edition_files::Column::WriteComplete, Expr::value(1))
            .filter(edition_files::Column::Destination.eq(destination))
            .filter(edition_files::Column::StorageKey.eq(key))
            .filter(edition_files::Column::OwnerKind.eq(owner.kind()))
            .filter(edition_files::Column::OwnerId.eq(owner.id()))
            .filter(edition_files::Column::Writer.eq(writer.as_str()))
            .exec(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(updated.rows_affected > 0)
    }

    /// Stores what a probe found in `owner`'s file at `key` on
    /// `destination`, its probe and its audio streams, stamped with the
    /// time of the write.
    ///
    /// The row is changed only while `owner` still holds the key, so a
    /// probe that finishes after another edition took the key over
    /// describes nothing. The probe and the streams land in one batch.
    ///
    /// # Returns
    ///
    /// `true` when the row was `owner`'s and now carries `probe`.
    ///
    /// # Errors
    ///
    /// Returns an error when `probe` or `streams` is not well formed
    /// ([`FileProbe::is_well_formed`], [`AudioStream::are_well_formed`])
    /// or the write fails.
    pub async fn set_edition_file_probe(
        &self,
        destination: &str,
        key: &str,
        owner: &FileOwner,
        probe: &FileProbe,
        streams: &[AudioStream],
    ) -> Result<bool> {
        self.write_file_probe(destination, key, &ProbeHolder::Owner(owner), probe, streams)
            .await
    }

    /// [`Self::set_edition_file_probe`] for the write that recorded the
    /// row: the row must also name `writer`, and the probe marks it
    /// write-complete, since it describes the bytes that write just put on
    /// the destination. Once a later writer recorded the key, this changes
    /// nothing, so an earlier write never describes or completes a row
    /// whose bytes are still being written.
    ///
    /// # Returns
    ///
    /// `true` when the row was `owner`'s and `writer`'s and now carries
    /// `probe`.
    ///
    /// # Errors
    ///
    /// Returns an error when `probe` or `streams` is not well formed or the
    /// write fails.
    pub async fn set_written_file_probe(
        &self,
        destination: &str,
        key: &str,
        owner: &FileOwner,
        writer: &AcquireWriter,
        probe: &FileProbe,
        streams: &[AudioStream],
    ) -> Result<bool> {
        self.write_file_probe(
            destination,
            key,
            &ProbeHolder::Written(owner, writer),
            probe,
            streams,
        )
        .await
    }

    /// Writes `probe` on the row of `key` on `destination` when it also
    /// matches `holder`, and replaces the row's streams with `streams`, in
    /// one batch.
    ///
    /// The stream rows carry the probe's stamp and are written only when
    /// the row carries it after the update, so a probe that matched no row
    /// leaves the streams as they were, and readers pair a file only with
    /// the streams of its current probe.
    async fn write_file_probe(
        &self,
        destination: &str,
        key: &str,
        holder: &ProbeHolder<'_>,
        probe: &FileProbe,
        streams: &[AudioStream],
    ) -> Result<bool> {
        if !probe.is_well_formed() {
            return Err(LibraryError::Invalid(
                "a file probe has a malformed media type, store or bitrate".to_string(),
            ));
        }
        if !AudioStream::are_well_formed(streams) {
            return Err(LibraryError::Invalid(
                "a file probe's audio streams are too many, repeat an id, mark two defaults \
                 or have an out-of-range value"
                    .to_string(),
            ));
        }
        let links = self.link_file_streams(holder.owner(), streams).await?;
        let stamp = now_str();
        let (held, held_values) = holder.condition();
        let complete = if holder.completes() {
            ", write_complete = 1"
        } else {
            ""
        };
        let mut values = vec![
            batch::text(&probe.content_type),
            batch::int_opt(probe.bitrate_kbps.map(i64::from)),
            batch::int(i64::from(probe.lossless)),
            batch::text_opt(probe.source_store.as_deref()),
            batch::text(&stamp),
            batch::text(destination),
            batch::text(key),
        ];
        values.extend(held_values);
        let mut statements = vec![batch::exec(
            &format!(
                "UPDATE edition_files SET content_type = ?, bitrate_kbps = ?, lossless = ?, \
                 source_store = ?, probed_at = ?{complete} \
                 WHERE destination = ? AND storage_key = ? AND {held}"
            ),
            values,
        )];
        let guard = "EXISTS (SELECT 1 FROM edition_files WHERE destination = ? \
                     AND storage_key = ? AND probed_at = ?)";
        let guard_values = || {
            vec![
                batch::text(destination),
                batch::text(key),
                batch::text(&stamp),
            ]
        };
        let mut delete = vec![batch::text(destination), batch::text(key)];
        delete.extend(guard_values());
        statements.push(batch::exec(
            &format!(
                "DELETE FROM edition_file_streams WHERE destination = ? AND storage_key = ? \
                 AND {guard}"
            ),
            delete,
        ));
        for ((index, stream), expression_id) in (0_i64..).zip(streams).zip(&links) {
            let mut values = vec![
                batch::text(destination),
                batch::text(key),
                batch::int(index),
                batch::text(&stamp),
                batch::int(i64::from(stream.track_ref)),
                batch::text_opt(stream.language.as_deref()),
                batch::text_opt(stream.name.as_deref()),
                batch::text(stream.role.as_str()),
                batch::int(i64::from(stream.is_default)),
                batch::int_opt(stream.alt_group.map(i64::from)),
                batch::text_opt(stream.codec.map(bookclerk_tags::AudioCodec::as_str)),
                batch::text_opt(
                    stream
                        .format
                        .aac_profile
                        .map(bookclerk_tags::AacProfile::as_str),
                ),
                batch::int_opt(stream.format.channels.map(i64::from)),
                batch::int_opt(stream.format.sample_rate_hz.map(i64::from)),
                batch::int_opt(stream.bitrate_kbps.map(i64::from)),
                batch::int_opt(stream.duration_ms.and_then(|ms| i64::try_from(ms).ok())),
                batch::text_opt(expression_id.as_deref()),
            ];
            values.extend(guard_values());
            statements.push(batch::exec(
                &format!(
                    "INSERT INTO edition_file_streams (destination, storage_key, stream_index, \
                     probed_at, track_ref, language, name, role, is_default, alt_group, codec, \
                     aac_profile, channels, sample_rate_hz, bitrate_kbps, duration_ms, \
                     expression_id) \
                     SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ? WHERE {guard}"
                ),
                values,
            ));
        }
        let operation_id = format!("file-probe-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(batch::rows_affected(&reply, 0) > 0)
    }

    /// Every audio file (primary audio, parts and chapters) recorded for
    /// edition `edition_id`, on every destination, with what the last probe
    /// of each found ([`ProbedAudioFile`]), in destination then key order.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn edition_audio_files(&self, edition_id: &str) -> Result<Vec<ProbedAudioFile>> {
        let owner = FileOwner::Edition(edition_id.to_owned());
        let rows = crate::store::keyset::read_keyset(
            self,
            edition_files::Entity::find()
                .filter(edition_files::Column::OwnerKind.eq(owner.kind()))
                .filter(edition_files::Column::OwnerId.eq(owner.id()))
                .filter(edition_files::Column::Role.is_in([
                    FileRole::Audio.as_str(),
                    FileRole::Part.as_str(),
                    FileRole::Chapter.as_str(),
                ])),
            &[
                edition_files::Column::Destination,
                edition_files::Column::StorageKey,
            ],
        )
        .await?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let rows_of_streams = read_keyset(
            self,
            edition_file_streams::Entity::find().filter(
                edition_file_streams::Column::StorageKey.in_subquery(
                    Query::select()
                        .column(edition_files::Column::StorageKey)
                        .from(edition_files::Entity)
                        .and_where(edition_files::Column::OwnerKind.eq(owner.kind()))
                        .and_where(edition_files::Column::OwnerId.eq(owner.id()))
                        .to_owned(),
                ),
            ),
            &[
                edition_file_streams::Column::Destination,
                edition_file_streams::Column::StorageKey,
                edition_file_streams::Column::StreamIndex,
            ],
        )
        .await?;
        // Grouped once, in stream order (the keyset order), so each file
        // takes its own rows without scanning the rest.
        let mut streams = StreamsByProbe::new();
        for stream in rows_of_streams {
            streams
                .entry((
                    stream.destination.clone(),
                    stream.storage_key.clone(),
                    stream.probed_at.clone(),
                ))
                .or_default()
                .push(stream);
        }
        Ok(rows
            .into_iter()
            .map(|row| probed_audio_file(row, &mut streams))
            .collect())
    }

    /// The writer of a branch's delivery that stored edition `edition_id`
    /// ([`AcquireWriter::for_offer`]), which another copy of the same files
    /// is recorded under too, so all of them stay known as that delivery.
    ///
    /// # Returns
    ///
    /// `None` when an acquire of this library wrote any of its audio, when
    /// several deliveries did, or when none is recorded.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn delivery_writer(&self, edition_id: &str) -> Result<Option<AcquireWriter>> {
        let mut writers: Vec<String> = edition_files::Entity::find()
            .select_only()
            .column(edition_files::Column::Writer)
            .distinct()
            .filter(edition_files::Column::OwnerKind.eq("edition"))
            .filter(edition_files::Column::OwnerId.eq(edition_id))
            .filter(edition_files::Column::Role.is_in([
                FileRole::Audio.as_str(),
                FileRole::Part.as_str(),
                FileRole::Chapter.as_str(),
            ]))
            .order_by_asc(edition_files::Column::Writer)
            .limit(2)
            .into_column(edition_files::Column::Writer)
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(match (writers.pop(), writers.is_empty()) {
            (Some(writer), true) if !writer.is_empty() && !AcquireWriter::is_acquire(&writer) => {
                Some(AcquireWriter::for_offer(&writer))
            }
            _ => None,
        })
    }

    /// One page of audio files (primary, parts and chapters) on
    /// `destinations` that were never probed (`probed_at` is empty): files
    /// stored before probes were recorded, or whose probe failed. In
    /// `(destination, storage_key)` order, after `after`.
    ///
    /// A row whose write is still marked unfinished counts once the key was
    /// recorded a day ago: no write takes that long, so it either ended
    /// without its mark being cleared or never will.
    ///
    /// # Arguments
    ///
    /// * `destinations` - Destination ids whose files the caller can read.
    /// * `written_before` - Only rows last written before this RFC 3339
    ///   time: an acquire records a key before it writes the file, so a
    ///   row written moments ago may still name bytes about to change.
    /// * `after` - The last `(destination, storage_key)` of the previous
    ///   page; `None` to start.
    /// * `limit` - Most rows to return, further capped at the database's
    ///   result-row limit.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn unprobed_audio_files(
        &self,
        destinations: &[String],
        written_before: &str,
        after: Option<(&str, &str)>,
        limit: u64,
    ) -> Result<Vec<UnprobedFile>> {
        if destinations.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = edition_files::Entity::find()
            .filter(edition_files::Column::Destination.is_in(destinations.iter().cloned()))
            .filter(edition_files::Column::ProbedAt.is_null())
            .filter(
                Condition::any()
                    .add(edition_files::Column::WriteComplete.eq(1))
                    .add(edition_files::Column::WrittenAt.lt(stale_write_before())),
            )
            .filter(edition_files::Column::WrittenAt.lt(written_before))
            .filter(edition_files::Column::Role.is_in([
                FileRole::Audio.as_str(),
                FileRole::Part.as_str(),
                FileRole::Chapter.as_str(),
            ]))
            .order_by_asc(edition_files::Column::Destination)
            .order_by_asc(edition_files::Column::StorageKey)
            .limit(limit.max(1).min(self.result_row_cap()));
        if let Some((destination, key)) = after {
            query = query.filter(
                Condition::any()
                    .add(edition_files::Column::Destination.gt(destination))
                    .add(
                        Condition::all()
                            .add(edition_files::Column::Destination.eq(destination))
                            .add(edition_files::Column::StorageKey.gt(key)),
                    ),
            );
        }
        Ok(query
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .filter_map(|row| {
                Some(UnprobedFile {
                    owner: FileOwner::from_row(&row.owner_kind, row.owner_id)?,
                    destination: row.destination,
                    storage_key: row.storage_key,
                    written_at: row.written_at,
                })
            })
            .collect())
    }

    /// Stores what a probe of `file` found, its probe and its audio
    /// streams, in one batch.
    ///
    /// The row is changed only while it is still unprobed, `file`'s owner
    /// still holds the key and the file is the one that was written at
    /// `file.written_at`, so a file replaced while it was read keeps no
    /// stale probe. Both results land together: a failed write leaves the
    /// row unprobed for the next walk.
    ///
    /// # Returns
    ///
    /// `true` when the row matched and now carries `probe` and `streams`.
    ///
    /// # Errors
    ///
    /// Returns an error when `probe` or `streams` is not well formed or the
    /// write fails.
    pub async fn set_backfilled_file_probe(
        &self,
        file: &UnprobedFile,
        probe: &FileProbe,
        streams: &[AudioStream],
    ) -> Result<bool> {
        self.write_file_probe(
            &file.destination,
            &file.storage_key,
            &ProbeHolder::Backfill(file),
            probe,
            streams,
        )
        .await
    }

    /// The one storefront that holds `edition_id`: the plain store id
    /// (the plugin's alias, `audible`) of its held listings when every
    /// holding is through the same plugin, else `None` (two plugins, none,
    /// or no plain id for the one plugin). An edition with an audio file of
    /// no library copy has none either: that file may be an upload, and the
    /// others may be converted from it. A probe of a file stored before
    /// probes were recorded takes its source store from here, since the
    /// file does not say.
    ///
    /// Listings name their plugin by its provenance-qualified key; the
    /// plain id is the alias the plugin's accounts carry.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub async fn sole_store_of_edition(&self, edition_id: &str) -> Result<Option<String>> {
        let files = self.edition_audio_files(edition_id).await?;
        if files.iter().any(|file| file.copy.is_none()) {
            return Ok(None);
        }
        let held = store_listings::Entity::find()
            .filter(store_listings::Column::EditionId.eq(edition_id))
            .filter(
                store_listings::Column::Id.in_subquery(
                    Query::select()
                        .column(holdings::Column::ListingId)
                        .from(holdings::Entity)
                        .to_owned(),
                ),
            );
        let plugins: std::collections::BTreeSet<String> =
            read_keyset(self, held, &[store_listings::Column::Id])
                .await?
                .into_iter()
                .map(|l| l.plugin_key)
                .collect();
        let mut plugins = plugins.into_iter();
        let (Some(plugin), None) = (plugins.next(), plugins.next()) else {
            return Ok(None);
        };
        let of_plugin = accounts::Entity::find().filter(accounts::Column::PluginKey.eq(plugin));
        let aliases: std::collections::BTreeSet<String> =
            read_keyset(self, of_plugin, &[accounts::Column::Id])
                .await?
                .into_iter()
                .map(|a| a.source)
                .collect();
        let mut aliases = aliases.into_iter();
        let (Some(store), None) = (aliases.next(), aliases.next()) else {
            return Ok(None);
        };
        let plain = !store.is_empty()
            && store.len() <= FileProbe::MAX_CONTENT_TYPE_BYTES
            && store
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'));
        Ok(plain.then_some(store))
    }

    /// What the last probe found in the file at `key` on `destination`;
    /// `None` when the key is unrecorded or was never probed.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn edition_file_probe(
        &self,
        destination: &str,
        key: &str,
    ) -> Result<Option<FileProbe>> {
        let row = edition_files::Entity::find_by_id((destination.to_string(), key.to_string()))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(row.and_then(|row| {
            row.probed_at.as_ref()?;
            Some(FileProbe {
                content_type: row.content_type?,
                bitrate_kbps: row.bitrate_kbps.and_then(|kbps| u32::try_from(kbps).ok()),
                lossless: row.lossless != 0,
                source_store: row.source_store,
            })
        }))
    }

    /// The library copy (`output.copies`) the file at `key` on
    /// `destination` belongs to; `None` when the key is unrecorded, belongs
    /// to no one copy, or names a copy this build cannot read.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn edition_file_copy(
        &self,
        destination: &str,
        key: &str,
    ) -> Result<Option<bookclerk_config::OutputCopy>> {
        let row = edition_files::Entity::find_by_id((destination.to_string(), key.to_string()))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(row.and_then(|row| {
            Some(bookclerk_config::OutputCopy {
                format: bookclerk_config::CopyFormat::parse(row.copy_format.as_deref()?)?,
                quality: bookclerk_config::CopyQuality::parse(row.copy_quality.as_deref()?)?,
            })
        }))
    }

    /// The audio keys (primary audio, parts and chapters) recorded for
    /// `owner` on `destination`: every file a copy of the edition's
    /// recording there needs. Each library copy's files (`output.copies`)
    /// come together, in playing order ([`crate::sort_in_playing_order`]).
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn audio_keys_of(&self, destination: &str, owner: &FileOwner) -> Result<Vec<String>> {
        let rows = crate::store::keyset::read_keyset(
            self,
            edition_files::Entity::find()
                .filter(edition_files::Column::Destination.eq(destination))
                .filter(edition_files::Column::OwnerKind.eq(owner.kind()))
                .filter(edition_files::Column::OwnerId.eq(owner.id()))
                .filter(edition_files::Column::Role.is_in([
                    FileRole::Audio.as_str(),
                    FileRole::Part.as_str(),
                    FileRole::Chapter.as_str(),
                ])),
            &[edition_files::Column::StorageKey],
        )
        .await?;
        let mut copies: std::collections::BTreeMap<_, Vec<edition_files::Model>> =
            std::collections::BTreeMap::new();
        for row in rows {
            copies
                .entry((row.copy_format.clone(), row.copy_quality.clone()))
                .or_default()
                .push(row);
        }
        Ok(copies
            .into_values()
            .flat_map(|mut files| {
                sort_in_playing_order(
                    &mut files,
                    |row| PlayingPosition::from_stored(row.play_order),
                    |row| &row.storage_key,
                );
                files.into_iter().map(|row| row.storage_key)
            })
            .collect())
    }

    /// True when another live edition's file is recorded, on any
    /// destination, at the name `stem` (a planned key without its
    /// extension): the key `stem` itself, `stem` with an extension in the
    /// same folder (`stem.cue`), or one of its part files
    /// (`stem — Part 1.m4b`). Another edition's files already live under
    /// that name, so an acquire of `owner` is refused rather than overwrite
    /// them. A longer name that only starts with `stem` (`stem Peaks.m4b`)
    /// is not the same name. A branch title's file, or a file of an edition
    /// no longer in the library, does not count: an acquire takes those
    /// keys over.
    ///
    /// A volume that ignores letter case or Unicode spelling (NTFS, APFS,
    /// many network shares) keeps `Live.m4b` and `live.m4b` as one file, so
    /// a key that differs from the name only there holds it too
    /// (`fold_name`). Every destination is held to that, whatever its own
    /// volume does: the files of one library move between them.
    ///
    /// # Arguments
    ///
    /// * `stem` - The planned key without its extension.
    /// * `call_number` - The call number `stem` is named with: only a key
    ///   that carries it too can fold to the same name. `None`, or one
    ///   `stem` does not carry, compares names exactly.
    /// * `owner` - The edition the acquire is for.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn name_held_by_another_owner(
        &self,
        stem: &str,
        call_number: Option<&str>,
        owner: &FileOwner,
    ) -> Result<bool> {
        let held = crate::store::keyset::read_keyset(
            self,
            name_held_query(stem, call_number, owner),
            &[
                edition_files::Column::Destination,
                edition_files::Column::StorageKey,
            ],
        )
        .await?;
        let stem = fold_name(stem);
        Ok(held
            .iter()
            .any(|row| key_has_name(&fold_name(&row.storage_key), &stem)))
    }
}

/// `text` as a volume that ignores case and Unicode spelling compares it:
/// every letter through its upper case to its lower case (so `ß` meets
/// `ss` and both small sigmas meet), composed (NFC).
///
/// Letters fold one at a time, never by their neighbours, so a name's start
/// folds to the start of the folded name. The database is not asked to
/// fold: its `lower()` folds ASCII letters only.
fn fold_name(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    text.nfd()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .nfc()
        .collect()
}

/// True when `key` is the name `stem` itself, `stem` with an extension in
/// the same folder, or one of its part files; both already folded
/// ([`fold_name`]).
fn key_has_name(key: &str, stem: &str) -> bool {
    key.strip_prefix(stem).is_some_and(|rest| {
        rest.is_empty() || ((rest.starts_with('.') || rest.starts_with(" — ")) && !rest.contains('/'))
    })
}

/// The files [`LibraryStore::name_held_by_another_owner`] compares with a
/// name: another live edition's files at the name `stem` as written, and
/// those whose key carries `call_number` in any ASCII case, which may fold
/// to it. Call numbers are ASCII, so the canonical `lower()` is enough to
/// find them, and few keys outside the edition's own carry one.
///
/// # Arguments
///
/// * `stem` - The planned key without its extension.
/// * `call_number` - The call number in `stem`; ignored when it is not
///   there.
/// * `owner` - The edition the acquire is for, whose own files do not count.
///
/// # Returns
///
/// The select over `edition_files`.
fn name_held_query(
    stem: &str,
    call_number: Option<&str>,
    owner: &FileOwner,
) -> sea_orm::Select<edition_files::Entity> {
    let number = call_number
        .map(str::to_ascii_lowercase)
        .filter(|number| !number.is_empty() && stem.to_ascii_lowercase().contains(number.as_str()));
    let named = Condition::any()
        .add(edition_files::Column::StorageKey.eq(stem))
        .add(one_file_after(&format!("{stem}.")))
        .add(one_file_after(&format!("{stem} — ")))
        .add_option(number.map(|number| {
            Expr::cust_with_values(
                "replace(lower(edition_files.storage_key), ?, '') <> \
                 lower(edition_files.storage_key)",
                [number],
            )
        }));
    let mine = Condition::all()
        .add(edition_files::Column::OwnerKind.eq(owner.kind()))
        .add(edition_files::Column::OwnerId.eq(owner.id()));
    let live_edition = Condition::all()
        .add(edition_files::Column::OwnerKind.eq("edition"))
        .add(
            edition_files::Column::OwnerId.in_subquery(
                Query::select()
                    .column(editions::Column::Id)
                    .from(editions::Entity)
                    .to_owned(),
            ),
        );
    edition_files::Entity::find()
        .filter(named)
        .filter(mine.not())
        .filter(live_edition)
}

/// A key that starts with `prefix` and has no `/` after it: a file in the
/// same folder whose name continues `prefix`.
///
/// Written with `substr` and `replace` rather than `LIKE`, because the
/// canonical SQL-v1 contract refuses `ESCAPE`, and a `LIKE` pattern without
/// it would read a `%` or `_` in the key as a wildcard. `substr` counts
/// characters on every engine, so the prefix is measured in characters.
///
/// # Arguments
///
/// * `prefix` - The start of the key, matched exactly.
///
/// # Returns
///
/// The condition on `edition_files.storage_key`.
fn one_file_after(prefix: &str) -> Condition {
    let chars = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
    let rest = chars.saturating_add(1);
    Condition::all()
        .add(Expr::cust_with_values(
            "substr(edition_files.storage_key, 1, ?) = ?",
            [sea_orm::Value::from(chars), sea_orm::Value::from(prefix)],
        ))
        .add(Expr::cust_with_values(
            "replace(substr(edition_files.storage_key, ?), '/', '') = \
             substr(edition_files.storage_key, ?)",
            [rest, rest],
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_of_several_streams_keeps_its_own_running_time() {
        let stream = |track_ref, is_default, ms: Option<u64>| bookclerk_tags::AudioStream {
            track_ref,
            language: Some("eng".into()),
            name: None,
            role: bookclerk_tags::StreamRole::Main,
            is_default,
            alt_group: None,
            codec: Some(bookclerk_tags::AudioCodec::Aac),
            format: bookclerk_tags::AudioFormat::default(),
            bitrate_kbps: None,
            duration: ms.map(|ms| bookclerk_tags::Duration {
                ms,
                precision: bookclerk_tags::DurationPrecision::Exact,
            }),
            chapters: Vec::new(),
            plays_file_chapters: false,
        };
        // The only stream takes the file's playable time.
        let one = AudioStream::all_from_tags(&[stream(0, true, Some(59_000))], Some(60_000));
        assert_eq!(one[0].duration_ms, Some(60_000));
        assert_eq!(one[0].language.as_deref(), Some("en"));
        // Several keep their own; one that states none, or zero, stays
        // unknown.
        let several = AudioStream::all_from_tags(
            &[
                stream(1, true, Some(60_000)),
                stream(2, false, Some(72_500)),
                stream(3, false, None),
                stream(4, false, Some(0)),
            ],
            Some(72_500),
        );
        let ms: Vec<_> = several.iter().map(|s| s.duration_ms).collect();
        assert_eq!(ms, [Some(60_000), Some(72_500), None, None]);
        // An empty track's zero is no running time, so the probe stays whole.
        assert!(AudioStream::are_well_formed(&several));
        let empty = AudioStream::all_from_tags(&[stream(0, true, Some(0))], None);
        assert_eq!(empty[0].duration_ms, None);
    }

    #[test]
    fn a_copys_recording_in_another_language_is_not_a_part() {
        let file = |destination: &str,
                    key: &str,
                    role,
                    copy: &str,
                    recorded: Option<&str>,
                    languages: &[&str]| ProbedAudioFile {
            position: None,
            destination: destination.into(),
            storage_key: key.into(),
            role,
            copy: bookclerk_config::OutputCopy::parse(copy).ok(),
            copy_language: recorded.map(str::to_owned),
            probe: None,
            streams: languages
                .iter()
                .enumerate()
                .map(|(at, language)| AudioStream {
                    track_ref: u32::try_from(at).unwrap_or(0),
                    language: Some((*language).to_owned()),
                    name: None,
                    role: bookclerk_tags::StreamRole::Main,
                    is_default: at == 0,
                    alt_group: None,
                    codec: None,
                    format: bookclerk_tags::AudioFormat::default(),
                    bitrate_kbps: None,
                    duration_ms: None,
                    expression_id: None,
                })
                .collect(),
        };
        let (en, es, und) = (Some("en"), Some("es"), Some("und"));
        let files = [
            file("local", "T (en).mp3", FileRole::Audio, "mp3:64k", en, &["en"]),
            file("local", "T (es).mp3", FileRole::Part, "mp3:64k", es, &["es"]),
            // Names say nothing: a Spanish recording named anything is
            // one, and an English part named for Spanish is a part.
            file("local", "Desert.mp3", FileRole::Part, "mp3:64k", es, &[]),
            file("local", "T (es) 2.mp3", FileRole::Part, "mp3:64k", en, &["es"]),
            // Another copy, another destination, a file of no copy.
            file("local", "m4b/T.m4b", FileRole::Audio, "m4b:original", None, &["fr"]),
            file("s3", "T (es).mp3", FileRole::Part, "mp3:96k", es, &["es"]),
            file("local", "up/T.mp3", FileRole::Part, "", es, &["es"]),
            // A copy split by chapter, in two languages.
            file("local", "c/01.mp3", FileRole::Chapter, "mp3_chapters:64k", en, &["en"]),
            file("local", "c/02.mp3", FileRole::Chapter, "mp3_chapters:64k", es, &["es"]),
            // A chapter-split copy kept as delivered: parts tagged in two
            // languages but recorded in none stay parts.
            file("s3", "d/Ch 01.mp3", FileRole::Chapter, "mp3_chapters:64k", None, &["en"]),
            file("s3", "d/Ch 02.mp3", FileRole::Chapter, "mp3_chapters:64k", None, &["es"]),
            // An unlabelled default stream's file and the French one.
            file("ovh", "U (und).mp3", FileRole::Audio, "mp3:64k", und, &[]),
            file("ovh", "U (fr).opus", FileRole::Part, "mp3:64k", Some("FR"), &["fr"]),
            file("ovh", "U 2.mp3", FileRole::Part, "mp3:64k", Some("UND"), &[]),
        ];
        let others = other_language_files(&files);
        assert_eq!(
            others,
            std::collections::HashSet::from([
                ("local".to_owned(), "T (es).mp3".to_owned()),
                ("local".to_owned(), "Desert.mp3".to_owned()),
                ("local".to_owned(), "c/02.mp3".to_owned()),
                ("ovh".to_owned(), "U (fr).opus".to_owned()),
            ])
        );
        assert!(
            other_language_files(&files[1..3]).is_empty(),
            "parts with no primary are not judged"
        );
        let mut two_primaries = files[..2].to_vec();
        two_primaries[1].role = FileRole::Audio;
        assert!(other_language_files(&two_primaries).is_empty());
    }

    #[test]
    fn roles_follow_the_extension() {
        assert_eq!(FileRole::for_key("A/T/T.m4b", None), FileRole::Audio);
        assert_eq!(
            FileRole::for_key("A/T/T - 02.mp3", Some("A/T/T - 01.mp3")),
            FileRole::Part
        );
        assert_eq!(FileRole::for_key("A/T/T.PDF", None), FileRole::Pdf);
        assert_eq!(FileRole::for_key("A/T/cover.jpg", None), FileRole::Cover);
        assert_eq!(FileRole::for_key("A/T/T.vtt", None), FileRole::Transcript);
        assert_eq!(FileRole::for_key("A/T/T.epub", None), FileRole::Epub);
        assert_eq!(FileRole::for_key("A/T/T.cue", None), FileRole::Sidecar);
        assert_eq!(FileRole::for_key("A/T/README", None), FileRole::Sidecar);
    }

    #[test]
    fn the_better_copy_is_lossless_then_higher_bitrate() {
        let probe = |lossless, bitrate_kbps| FileProbe {
            content_type: "audio/mp4".into(),
            bitrate_kbps,
            lossless,
            source_store: None,
        };
        // Lossless beats lossy whatever the bitrates say.
        assert!(probe(true, Some(700)).is_better_than(&probe(false, Some(900))));
        assert!(!probe(false, Some(900)).is_better_than(&probe(true, Some(700))));
        assert!(probe(true, None).is_better_than(&probe(false, Some(64))));
        // Within a kind the higher bitrate wins, and equals keep what is there.
        assert!(probe(false, Some(128)).is_better_than(&probe(false, Some(64))));
        assert!(!probe(false, Some(64)).is_better_than(&probe(false, Some(128))));
        assert!(!probe(false, Some(64)).is_better_than(&probe(false, Some(64))));
        // An unknown bitrate never replaces a known one.
        assert!(probe(false, Some(32)).is_better_than(&probe(false, None)));
        assert!(!probe(false, None).is_better_than(&probe(false, Some(32))));
        assert!(!probe(false, None).is_better_than(&probe(false, None)));
    }

    #[test]
    fn stored_spellings_round_trip() {
        for role in FileRole::ALL {
            assert_eq!(FileRole::parse(role.as_str()), role);
        }
        assert_eq!(FileRole::parse("unknown"), FileRole::Sidecar);
        assert_eq!(
            FileOwner::from_row("edition", "e1".into()),
            Some(FileOwner::Edition("e1".into()))
        );
        assert_eq!(FileOwner::from_row("x", "e1".into()), None);
    }

    #[test]
    fn names_fold_the_way_a_case_blind_volume_compares_them() {
        for (one, other) in [
            ("7kmd2x0q/Live", "7KMD2X0Q/live"),
            ("7kmd2x0q/ÉTÉ", "7kmd2x0q/e\u{301}te\u{301}"),
            ("7kmd2x0q/Straße", "7kmd2x0q/STRASSE"),
            ("7kmd2x0q/ΟΔΟΣ", "7kmd2x0q/οδος"),
        ] {
            let stem = fold_name(one);
            assert_eq!(stem, fold_name(other));
            for file in [
                other.to_owned(),
                format!("{other}.m4b"),
                format!("{other} — Part 1.m4b"),
            ] {
                assert!(key_has_name(&fold_name(&file), &stem), "{file}");
            }
            for file in [format!("{other} Peaks.m4b"), format!("{other}.d/x.m4b")] {
                assert!(!key_has_name(&fold_name(&file), &stem), "{file}");
            }
        }
    }

    /// The name check is one the database plugin checks against the SQL-v1 grammar and types
    /// before it runs; a form the contract refuses (such as `LIKE … ESCAPE`)
    /// fails every acquire. The in-memory test stores do not check, so this
    /// stamps the statement the way the proxy does.
    #[test]
    fn the_name_check_passes_the_canonical_grammar_and_type_checker() {
        let owner = FileOwner::Edition("e1".into());
        for (stem, number) in [
            ("A/T/T", None),
            ("A/100%_done\\x/T", None),
            ("A/7kmd2x0q/T", Some("7kmd2x0q")),
        ] {
            let inner = bookclerk_db_exec::build_canonical(&name_held_query(stem, number, &owner));
            let sql = crate::unquote_sea_identifiers(&inner.sql);
            bookclerk_plugin_abi::validate_sql_v1_grammar(&sql, false)
                .unwrap_or_else(|err| panic!("{sql}: {err}"));
            let parameters = inner
                .values
                .iter()
                .flat_map(|values| values.0.iter())
                .map(|value| bookclerk_db_exec::db_value_from_sea(value).unwrap())
                .collect();
            let req = bookclerk_plugin_abi::ExecuteRequest {
                operation_id: "name-held".into(),
                request_hash: String::new(),
                deadline_unix_ms: 0,
                statements: vec![bookclerk_plugin_abi::TypedDbStatement {
                    sql: sql.clone(),
                    parameters,
                    kind: bookclerk_plugin_abi::DbPlanStatementKind::Select,
                    max_rows: 0,
                    result_selection: bookclerk_plugin_abi::DbResultSelection::Rows,
                    parameter_sets: Vec::new(),
                }],
            };
            bookclerk_db_exec::stamp_adapter_execute(req, &crate::migrations::host_sql_type_env())
                .unwrap_or_else(|err| panic!("{sql}: {err}"));
        }
    }
}
