//! Each edition's copies at each output destination (`edition_copies`).
//!
//! An acquire writes to every destination in its target set at once and
//! succeeds as soon as one of them holds the complete files (storage
//! destinations ADR, `docs/adr/storage-destinations.md`, decision 3). Each
//! destination's outcome is recorded here, one row per output copy
//! ([`CopyLabel`]: the main output, each `output.copies` entry, and each
//! language of a copy made per language): [`CopyState::Stored`] with the
//! copy's primary audio key there, or [`CopyState::Pending`] with the
//! failure and the time the next background attempt is due. A copy that
//! keeps failing turns [`CopyState::Failed`] after [`MAX_COPY_ATTEMPTS`]
//! and is left for the operator (a forced acquire tries it again).
//!
//! Acquire candidate selection reads these rows: an acquired edition is
//! visited again while a destination whose filter takes it has a copy due
//! for another attempt ([`EditionCopy::wants_attempt`]) or no row at all.
//! A destination with no row has never
//! been given the edition, so an edition acquired before the destination
//! existed, or before its filter took the edition, is copied there by the
//! next acquire run.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use bookclerk_config::{CopyFormat, CopyQuality, OutputCopy};
use chrono::{DateTime, SecondsFormat, Utc};
use sea_orm::sea_query::{OnConflict, Query};
use sea_orm::{ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter};

use super::edition_files::{CopySupplier, FileOrigin};
use super::keyset::read_keyset;
use super::personal_merge::CopyTimelineCut;
use super::playback::{rebase_probe, rebase_progress, RebasedPositions};
use super::LibraryStore;
use crate::entities::{edition_copies, edition_files, editions, expressions, works};
use crate::error::{LibraryError, Result};
use crate::store_support::{batch, bump_if_any, LiveTopic};
use crate::FileRole;

/// Failed attempts after which a pending copy turns [`CopyState::Failed`]
/// and is no longer retried in the background.
pub const MAX_COPY_ATTEMPTS: u32 = 8;

/// Columns one `edition_copies` row binds on insert.
const COPY_COLUMNS: usize = 14;

/// Delay before the first background retry of a failed copy; each later
/// failure doubles it, up to [`COPY_RETRY_MAX_DELAY`].
pub const COPY_RETRY_BASE_DELAY: Duration = Duration::from_secs(5 * 60);

/// The longest delay between two background retries of one copy.
pub const COPY_RETRY_MAX_DELAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Which of an edition's copies on one destination a row is about.
///
/// The default label names no copy: audio that is not one of the library's
/// output copies as far as Bookclerk knows, such as a branch's upload.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CopyLabel {
    /// The output copy; `None` when the files are of no known one.
    copy: Option<OutputCopy>,
    /// The language of the recording, trimmed and in lower case, when the
    /// copy is made once per language; never set without a copy.
    language: Option<String>,
}

impl CopyLabel {
    /// The label of `copy` in `language`, spelled as `edition_files` spells
    /// it. A language without a copy, and an empty one, are dropped.
    #[must_use]
    pub fn new(copy: Option<OutputCopy>, language: Option<&str>) -> Self {
        let language = copy
            .as_ref()
            .and(language)
            .map(|language| language.trim().to_ascii_lowercase())
            .filter(|language| !language.is_empty());
        Self { copy, language }
    }

    /// The output copy; `None` when the files are of no known one.
    #[must_use]
    pub fn copy(&self) -> Option<&OutputCopy> {
        self.copy.as_ref()
    }

    /// The language, when the copy is made once per language.
    #[must_use]
    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    /// The `copy_format`, `copy_quality` and `copy_language` columns: empty
    /// for a part the label does not have.
    pub(crate) fn columns(&self) -> [String; 3] {
        let (format, quality) = match &self.copy {
            Some(copy) => (copy.format.as_str().to_owned(), copy.quality.to_string()),
            None => (String::new(), String::new()),
        };
        [format, quality, self.language.clone().unwrap_or_default()]
    }

    /// The label three stored columns spell; `None` for a copy this build
    /// does not know.
    pub(crate) fn from_columns(format: &str, quality: &str, language: &str) -> Option<Self> {
        let copy = if format.is_empty() && quality.is_empty() {
            None
        } else {
            Some(OutputCopy {
                format: CopyFormat::parse(format)?,
                quality: CopyQuality::parse(quality)?,
            })
        };
        Some(Self::new(copy, Some(language)))
    }

    /// The label a recorded file carries; the default label for a copy this
    /// build does not know.
    pub(crate) fn of_file(file: &edition_files::Model) -> Self {
        Self::from_columns(
            file.copy_format.as_deref().unwrap_or_default(),
            file.copy_quality.as_deref().unwrap_or_default(),
            file.copy_language.as_deref().unwrap_or_default(),
        )
        .unwrap_or_default()
    }

    /// Whether files labelled `other` may be this copy's: the labels are
    /// the same, or one of them names no copy.
    pub(crate) fn may_be(&self, other: &Self) -> bool {
        self == other || self.copy.is_none() || other.copy.is_none()
    }
}

impl std::fmt::Display for CopyLabel {
    /// Writes the copy (`mp3:64k`), with its language when it has one, or
    /// `unnamed`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.copy, &self.language) {
            (Some(copy), Some(language)) => write!(f, "{copy} ({language})"),
            (Some(copy), None) => write!(f, "{copy}"),
            (None, _) => f.write_str("unnamed"),
        }
    }
}

/// Where an edition's copy at one destination stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CopyState {
    /// The destination holds the complete files.
    Stored,
    /// A write failed or the destination was unavailable; the copy is
    /// retried once its delay has passed.
    Pending,
    /// The copy failed [`MAX_COPY_ATTEMPTS`] times in a row and is no
    /// longer retried on its own.
    Failed,
    /// The destination's file disappeared outside Bookclerk and
    /// `output.missing_files` is `mark_missing`: the copy is left alone
    /// until an acquire of the title writes it again.
    Missing,
}

impl CopyState {
    /// Every state, in stored order (the `edition_copies.state` CHECK list).
    pub const ALL: [Self; 4] = [Self::Stored, Self::Pending, Self::Failed, Self::Missing];

    /// The stored spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Pending => "pending",
            Self::Failed => "failed",
            Self::Missing => "missing",
        }
    }

    /// The state a stored spelling names; `None` for one this build does
    /// not know.
    #[must_use]
    pub fn parse(stored: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.as_str() == stored)
    }
}

/// One of an edition's copies at one destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionCopy {
    /// The edition (`editions.id`).
    pub edition_id: String,
    /// The destination's plugin instance id.
    pub destination: String,
    /// Which of the edition's copies there it is.
    pub label: CopyLabel,
    /// Where the copy stands.
    pub state: CopyState,
    /// The copy's primary audio key on the destination, once a write there
    /// was stored.
    pub storage_key: Option<String>,
    /// Failed writes since the copy was last stored.
    pub attempts: u32,
    /// When the next background attempt is due; `None` unless pending.
    pub next_attempt_at: Option<DateTime<Utc>>,
    /// The last write failure; `None` once stored.
    pub last_error: Option<String>,
    /// The version of the row this was read from: every write of the copy
    /// replaces it.
    pub write_id: String,
}

impl EditionCopy {
    /// Whether an acquire at `now` should write this copy: a pending copy
    /// whose delay has passed. A stored copy needs nothing, a failed or
    /// missing one waits for an acquire of its title, and a pending one
    /// waits out its delay.
    #[must_use]
    pub fn wants_attempt(&self, now: DateTime<Utc>) -> bool {
        match self.state {
            CopyState::Stored | CopyState::Failed | CopyState::Missing => false,
            CopyState::Pending => self.next_attempt_at.is_none_or(|due| due <= now),
        }
    }

    /// The copy a stored row describes; `None` for a state or an output
    /// copy this build does not know.
    fn from_row(row: edition_copies::Model) -> Option<Self> {
        Some(Self {
            state: CopyState::parse(&row.state)?,
            label: CopyLabel::from_columns(
                &row.copy_format,
                &row.copy_quality,
                &row.copy_language,
            )?,
            attempts: u32::try_from(row.attempts).unwrap_or(u32::MAX),
            next_attempt_at: row.next_attempt_at.as_deref().and_then(parse_time),
            edition_id: row.edition_id,
            destination: row.destination,
            storage_key: row.storage_key,
            last_error: row.last_error,
            write_id: row.write_id,
        })
    }
}

/// A copy a destination holds, with what its primary audio's row says of
/// it ([`LibraryStore::stored_copies_of_work`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCopy {
    /// The copy.
    pub copy: EditionCopy,
    /// When its primary audio was last written (RFC 3339); `None` when the
    /// file has no row.
    pub written_at: Option<String>,
    /// Plain id of the store the audio was downloaded from, when known.
    pub source_store: Option<String>,
    /// Average audio bitrate in kilobits per second, once probed.
    pub bitrate_kbps: Option<u32>,
    /// The branch that sent the copy, or the copy it was made from; `None`
    /// for one downloaded here.
    pub supplier: Option<CopySupplier>,
}

/// The delay before the next background attempt of a copy that has now
/// failed `attempts` times (1 for the first failure):
/// [`COPY_RETRY_BASE_DELAY`] doubled per earlier failure, capped at
/// [`COPY_RETRY_MAX_DELAY`].
#[must_use]
pub fn copy_retry_delay(attempts: u32) -> Duration {
    let doublings = attempts.saturating_sub(1).min(16);
    COPY_RETRY_BASE_DELAY
        .saturating_mul(1u32 << doublings)
        .min(COPY_RETRY_MAX_DELAY)
}

/// `at` in the stored form: RFC 3339 in UTC to the second, so stored times
/// order the same as text and as instants.
fn stored_time(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// A stored time; `None` when the text is not RFC 3339.
fn parse_time(stored: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(stored)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// A fresh `edition_copies.write_id`: every write of a copy sets one.
pub(crate) fn new_write_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// `edition_copies`' primary key: the order its rows are read in.
pub(crate) const COPY_KEY: [edition_copies::Column; 5] = [
    edition_copies::Column::EditionId,
    edition_copies::Column::Destination,
    edition_copies::Column::CopyFormat,
    edition_copies::Column::CopyQuality,
    edition_copies::Column::CopyLanguage,
];

/// The condition that names one copy's row, for a statement on
/// `edition_copies`; [`copy_row_binds`] gives its binds.
pub(crate) const COPY_ROW: &str = "edition_id = ? AND destination = ? AND copy_format = ? \
     AND copy_quality = ? AND copy_language = ?";

/// The binds of [`COPY_ROW`].
pub(crate) fn copy_row_binds(
    edition_id: &str,
    destination: &str,
    label: &CopyLabel,
) -> Vec<bookclerk_plugin_abi::DbValue> {
    let mut binds = vec![batch::text(edition_id), batch::text(destination)];
    binds.extend(label.columns().iter().map(|column| batch::text(column)));
    binds
}

/// The label columns of a row.
fn label_columns(row: &edition_copies::Model) -> [String; 3] {
    [
        row.copy_format.clone(),
        row.copy_quality.clone(),
        row.copy_language.clone(),
    ]
}

/// The select for one copy's row.
fn copy_row(
    edition_id: &str,
    destination: &str,
    label: &CopyLabel,
) -> sea_orm::Select<edition_copies::Entity> {
    let [format, quality, language] = label.columns();
    edition_copies::Entity::find_by_id((
        edition_id.to_owned(),
        destination.to_owned(),
        format,
        quality,
        language,
    ))
}

impl LibraryStore {
    /// Records that `destination` holds the complete files of `edition_id`'s
    /// copy `label`, with its primary audio at `storage_key` there. Clears
    /// any pending retry.
    ///
    /// A key belongs to one copy: a row that held `storage_key` under
    /// another label (audio recorded before anyone named its copy) becomes
    /// this copy's.
    ///
    /// The copy takes the timeline cut its file was written with
    /// ([`Self::set_written_file_origin`]); a key with no recorded file keeps
    /// the cut the copy had. When the copy here had another known cut, every
    /// listener's position measured with that cut moves onto the new
    /// timeline in the same batch, and the runtime a player reported for
    /// the replaced copy is dropped, so neither can be lost apart from the
    /// other. A position measured on another stored copy with a cut of its
    /// own stays: it moves when its listener plays this one.
    ///
    /// # Errors
    ///
    /// Returns an error when the read or the write fails; nothing is
    /// written then, and recording the copy again records its cut too.
    pub async fn set_copy_stored(
        &self,
        edition_id: &str,
        destination: &str,
        label: &CopyLabel,
        storage_key: &str,
    ) -> Result<()> {
        let here = self.copies_on(edition_id, destination).await?;
        let own = here.iter().find(|row| label_columns(row) == label.columns());
        // The key's rows under other labels: at most one becomes this
        // copy's, the rest go. A named copy that only waits for a retry
        // keeps its row, since the retry is still owed.
        let mut same_key = here.iter().filter(|row| {
            row.storage_key.as_deref() == Some(storage_key)
                && label_columns(row) != label.columns()
                && (row.copy_format.is_empty()
                    || row.state != CopyState::Pending.as_str())
        });
        let relabelled = if own.is_none() { same_key.next() } else { None };
        let file = self.file_of_edition(edition_id, destination, storage_key).await?;
        let cut = match &file {
            Some(file) => CopyTimelineCut::from_stored(file.lead_in_cut_ms, file.tail_cut_ms),
            None => own.or(relabelled).and_then(|copy| {
                CopyTimelineCut::from_stored(copy.lead_in_cut_ms, copy.tail_cut_ms)
            }),
        };
        let (lead_in_cut, tail_cut) = CopyTimelineCut::to_stored(cut);
        let now = stored_time(Utc::now());
        let write_id = new_write_id();
        let mut statements = Vec::new();
        let on_row = |row: &edition_copies::Model, mut binds: Vec<_>| {
            binds.extend(
                [
                    &row.edition_id,
                    &row.destination,
                    &row.copy_format,
                    &row.copy_quality,
                    &row.copy_language,
                    &row.write_id,
                ]
                .map(|column| batch::text(column)),
            );
            binds
        };
        if let Some(row) = relabelled {
            let named = label.columns().iter().map(|c| batch::text(c)).collect();
            statements.push(batch::exec(
                &format!(
                    "UPDATE edition_copies SET copy_format = ?, copy_quality = ?, \
                     copy_language = ? WHERE {COPY_ROW} AND write_id = ?"
                ),
                on_row(row, named),
            ));
        }
        for row in same_key {
            statements.push(batch::exec(
                &format!("DELETE FROM edition_copies WHERE {COPY_ROW} AND write_id = ?"),
                on_row(row, Vec::new()),
            ));
        }
        if let Some(cut) = cut {
            // Before the copy's row takes the new cut, which tells the
            // positions measured on the replaced one; the bump reads them
            // before they move.
            let whose = RebasedPositions::MeasuredOn {
                destination,
                label,
                write_id: None,
            };
            statements.push(bump_if_any(
                LiveTopic::Playback,
                rebase_probe(edition_id, whose, cut),
            ));
            statements.push(rebase_progress(edition_id, whose, cut));
        }
        let mut inserted = copy_row_binds(edition_id, destination, label);
        inserted.extend([batch::text(CopyState::Stored.as_str()), batch::text(&now)]);
        let mut updated = vec![
            batch::text(CopyState::Stored.as_str()),
            batch::text(storage_key),
            batch::text(&now),
            batch::text(&write_id),
            batch::int_opt(lead_in_cut),
            batch::int_opt(tail_cut),
        ];
        updated.extend(copy_row_binds(edition_id, destination, label));
        statements.extend([
            batch::exec(
                "INSERT OR IGNORE INTO edition_copies \
                 (edition_id, destination, copy_format, copy_quality, copy_language, \
                 state, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
                inserted,
            ),
            batch::exec(
                &format!(
                    "UPDATE edition_copies SET state = ?, storage_key = ?, attempts = 0, \
                     next_attempt_at = NULL, last_error = NULL, updated_at = ?, write_id = ?, \
                     lead_in_cut_ms = ?, tail_cut_ms = ? WHERE {COPY_ROW}"
                ),
                updated,
            ),
        ]);
        let operation_id = format!("copy-stored-{write_id}");
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// The rows of `edition_id`'s copies on `destination`, in key order.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    async fn copies_on(
        &self,
        edition_id: &str,
        destination: &str,
    ) -> Result<Vec<edition_copies::Model>> {
        super::keyset::read_keyset(
            self,
            edition_copies::Entity::find()
                .filter(edition_copies::Column::EditionId.eq(edition_id))
                .filter(edition_copies::Column::Destination.eq(destination)),
            &COPY_KEY,
        )
        .await
    }

    /// The recorded file at `key` on `destination`, when it is
    /// `edition_id`'s.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    async fn file_of_edition(
        &self,
        edition_id: &str,
        destination: &str,
        key: &str,
    ) -> Result<Option<edition_files::Model>> {
        Ok(
            edition_files::Entity::find_by_id((destination.to_owned(), key.to_owned()))
                .one(self.db())
                .await
                .map_err(LibraryError::Orm)?
                .filter(|file| file.owner_kind == "edition" && file.owner_id == edition_id),
        )
    }

    /// How much of the store's timeline one of `edition_id`'s copies on
    /// `destination` leaves out.
    ///
    /// # Arguments
    ///
    /// * `edition_id` - The edition.
    /// * `destination` - The destination's plugin instance id.
    /// * `key` - A file of the copy meant, such as the one being played:
    ///   the copy whose primary audio it is, as [`Self::set_copy_stored`]
    ///   recorded it, else what the file itself was recorded with. `None`,
    ///   or a key nothing records, means the first stored copy there.
    ///
    /// # Returns
    ///
    /// `None` when there is no copy there or its cut is unknown.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn copy_cut(
        &self,
        edition_id: &str,
        destination: &str,
        key: Option<&str>,
    ) -> Result<Option<CopyTimelineCut>> {
        let copies = self.copies_on(edition_id, destination).await?;
        if let Some(key) = key {
            if let Some(copy) = copies
                .iter()
                .find(|copy| copy.storage_key.as_deref() == Some(key))
            {
                return Ok(CopyTimelineCut::from_stored(
                    copy.lead_in_cut_ms,
                    copy.tail_cut_ms,
                ));
            }
            if let Some(file) = self.file_of_edition(edition_id, destination, key).await? {
                return Ok(CopyTimelineCut::from_stored(
                    file.lead_in_cut_ms,
                    file.tail_cut_ms,
                ));
            }
        }
        Ok(copies
            .iter()
            .find(|copy| copy.state == CopyState::Stored.as_str())
            .or(copies.first())
            .and_then(|copy| CopyTimelineCut::from_stored(copy.lead_in_cut_ms, copy.tail_cut_ms)))
    }

    /// Forgets `copy` as it was read: a copy the library no longer makes
    /// there. Its files, and their rows, are left alone.
    ///
    /// # Returns
    ///
    /// `false` when the copy was written since it was read; it then stays.
    ///
    /// # Errors
    ///
    /// Returns an error when the write fails.
    pub async fn forget_copy(&self, copy: &EditionCopy) -> Result<bool> {
        let [format, quality, language] = copy.label.columns();
        let deleted = edition_copies::Entity::delete_many()
            .filter(edition_copies::Column::EditionId.eq(&copy.edition_id))
            .filter(edition_copies::Column::Destination.eq(&copy.destination))
            .filter(edition_copies::Column::CopyFormat.eq(format))
            .filter(edition_copies::Column::CopyQuality.eq(quality))
            .filter(edition_copies::Column::CopyLanguage.eq(language))
            .filter(edition_copies::Column::WriteId.eq(&copy.write_id))
            .exec(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(deleted.rows_affected > 0)
    }

    /// Records that writing `edition_id`'s copy `label` to `destination`
    /// failed with `error` at `now`. The copy turns pending with its next
    /// attempt due after [`copy_retry_delay`], or failed once it has failed
    /// [`MAX_COPY_ATTEMPTS`] times. A key an earlier stored copy recorded is
    /// kept.
    ///
    /// The attempt count is read, then written: the acquire job that writes
    /// an edition holds the node's work lock, so two writes of one copy do
    /// not race.
    ///
    /// # Returns
    ///
    /// The copy's state after the failure.
    ///
    /// # Errors
    ///
    /// Returns an error when the read or the write fails.
    pub async fn set_copy_pending(
        &self,
        edition_id: &str,
        destination: &str,
        label: &CopyLabel,
        error: &str,
        now: DateTime<Utc>,
    ) -> Result<CopyState> {
        let before = copy_row(edition_id, destination, label)
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        let (attempts, storage_key) = match before {
            Some(row) => (
                u32::try_from(row.attempts)
                    .unwrap_or(u32::MAX)
                    .saturating_add(1),
                row.storage_key,
            ),
            None => (1, None),
        };
        let (state, next_attempt_at) = if attempts >= MAX_COPY_ATTEMPTS {
            (CopyState::Failed, None)
        } else {
            let delay = chrono::Duration::from_std(copy_retry_delay(attempts))
                .unwrap_or(chrono::Duration::MAX);
            (CopyState::Pending, Some(stored_time(now + delay)))
        };
        let [copy_format, copy_quality, copy_language] = label.columns();
        let row = edition_copies::ActiveModel {
            edition_id: Set(edition_id.to_owned()),
            destination: Set(destination.to_owned()),
            copy_format: Set(copy_format),
            copy_quality: Set(copy_quality),
            copy_language: Set(copy_language),
            state: Set(state.as_str().to_owned()),
            storage_key: Set(storage_key),
            attempts: Set(i64::from(attempts)),
            next_attempt_at: Set(next_attempt_at),
            last_error: Set(Some(error.to_owned())),
            updated_at: Set(stored_time(now)),
            write_id: Set(new_write_id()),
            // Only a new row takes these: an earlier copy's file may still
            // be there, so its cut stays with its key (below).
            lead_in_cut_ms: Set(None),
            tail_cut_ms: Set(None),
        };
        edition_copies::Entity::insert(row)
            .on_conflict(
                OnConflict::columns(COPY_KEY)
                .update_columns([
                    edition_copies::Column::State,
                    edition_copies::Column::StorageKey,
                    edition_copies::Column::Attempts,
                    edition_copies::Column::NextAttemptAt,
                    edition_copies::Column::LastError,
                    edition_copies::Column::UpdatedAt,
                    edition_copies::Column::WriteId,
                ])
                .to_owned(),
            )
            .exec_without_returning(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(state)
    }

    /// Records each stored copy of `edition_id` whose primary audio file is
    /// recorded on a destination (`edition_files`, role `audio`) and that
    /// has no row yet.
    ///
    /// An edition acquired before copies were recorded has files but no
    /// copy rows; its audio rows say where the acquire wrote it. Call this
    /// only for an acquired edition: an acquire records each key just
    /// before writing it, so a row alone does not prove the write
    /// finished. Existing copy rows are never changed.
    ///
    /// # Returns
    ///
    /// How many copies were recorded.
    ///
    /// # Errors
    ///
    /// Returns an error when the read or a write fails.
    pub async fn record_copies_from_files(&self, edition_id: &str) -> Result<usize> {
        let files = super::keyset::read_keyset(
            self,
            edition_files::Entity::find()
                .filter(edition_files::Column::OwnerKind.eq("edition"))
                .filter(edition_files::Column::OwnerId.eq(edition_id))
                .filter(edition_files::Column::Role.eq(FileRole::Audio.as_str())),
            &[
                edition_files::Column::Destination,
                edition_files::Column::StorageKey,
            ],
        )
        .await?;
        let now = stored_time(Utc::now());
        // One row per copy: its first audio file in key order, as
        // the row-at-a-time inserts this replaces kept. The rows go in as
        // few multi-row inserts as the backend's binds and statement size
        // admit (usually one).
        let mut seen = BTreeSet::new();
        let rows: Vec<edition_copies::ActiveModel> = files
            .into_iter()
            .map(|file| (CopyLabel::of_file(&file).columns(), file))
            .filter(|(label, file)| seen.insert((file.destination.clone(), label.clone())))
            .map(|([format, quality, language], file)| edition_copies::ActiveModel {
                edition_id: Set(edition_id.to_owned()),
                destination: Set(file.destination),
                copy_format: Set(format),
                copy_quality: Set(quality),
                copy_language: Set(language),
                state: Set(CopyState::Stored.as_str().to_owned()),
                storage_key: Set(Some(file.storage_key)),
                attempts: Set(0),
                next_attempt_at: Set(None),
                last_error: Set(None),
                updated_at: Set(now.clone()),
                write_id: Set(new_write_id()),
                lead_in_cut_ms: Set(file.lead_in_cut_ms),
                tail_cut_ms: Set(file.tail_cut_ms),
            })
            .collect();
        let insert = |part: &[edition_copies::ActiveModel]| {
            edition_copies::Entity::insert_many(part.iter().cloned()).on_conflict(
                OnConflict::columns(COPY_KEY)
                .do_nothing()
                .to_owned(),
            )
        };
        let fits = |part: &[edition_copies::ActiveModel]| {
            crate::store_support::sea_exec(&insert(part))
                .map_or(true, |stmt| self.admits_read(&stmt))
        };
        let mut recorded = 0;
        for part in
            super::holdings::fitting_chunks(&rows, self.wide_lookup_chunk() / COPY_COLUMNS, fits)
        {
            let inserted = insert(part)
                .exec_without_returning(self.db())
                .await
                .map_err(LibraryError::Orm)?;
            recorded += usize::try_from(inserted).unwrap_or(usize::MAX);
        }
        Ok(recorded)
    }

    /// Every recorded copy of the editions in `edition_ids`, ordered by
    /// edition, destination, then label. Rows in a state or of an output
    /// copy this build does not know are left out.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn copies_of_editions(&self, edition_ids: &[String]) -> Result<Vec<EditionCopy>> {
        let copies = super::library_model::find_chunked_paged::<edition_copies::Entity, _>(
            self,
            edition_ids,
            &COPY_KEY,
            |part| {
                edition_copies::Entity::find()
                    .filter(edition_copies::Column::EditionId.is_in(part.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .filter_map(EditionCopy::from_row)
        .collect();
        Ok(copies)
    }

    /// Every copy some destination holds of the editions of `work_id`, with
    /// where each came from, in the order of edition, destination and
    /// format.
    ///
    /// # Returns
    ///
    /// `None` when there is no such work.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub async fn stored_copies_of_work(&self, work_id: &str) -> Result<Option<Vec<StoredCopy>>> {
        if works::Entity::find_by_id(work_id)
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .is_none()
        {
            return Ok(None);
        }
        let in_work = Query::select()
            .column(expressions::Column::Id)
            .from(expressions::Entity)
            .and_where(expressions::Column::WorkId.eq(work_id))
            .to_owned();
        let edition_ids: Vec<String> = read_keyset(
            self,
            editions::Entity::find().filter(editions::Column::ExpressionId.in_subquery(in_work)),
            &[editions::Column::Id],
        )
        .await?
        .into_iter()
        .map(|edition| edition.id)
        .collect();
        let copies = self.copies_of_editions(&edition_ids).await?;
        let mut files: HashMap<(String, String), edition_files::Model> =
            super::library_model::find_chunked_paged::<edition_files::Entity, _>(
                self,
                &edition_ids,
                &[
                    edition_files::Column::Destination,
                    edition_files::Column::StorageKey,
                ],
                |part| {
                    edition_files::Entity::find()
                        .filter(edition_files::Column::OwnerKind.eq("edition"))
                        .filter(edition_files::Column::OwnerId.is_in(part.iter().cloned()))
                        .filter(edition_files::Column::Role.eq(FileRole::Audio.as_str()))
                },
            )
            .await?
            .into_iter()
            .map(|file| ((file.destination.clone(), file.storage_key.clone()), file))
            .collect();
        Ok(Some(
            copies
                .into_iter()
                .filter(|copy| copy.state == CopyState::Stored)
                .map(|copy| {
                    let file = copy
                        .storage_key
                        .clone()
                        .and_then(|key| files.remove(&(copy.destination.clone(), key)));
                    StoredCopy {
                        written_at: file.as_ref().map(|file| file.written_at.clone()),
                        source_store: file.as_ref().and_then(|file| file.source_store.clone()),
                        bitrate_kbps: file
                            .as_ref()
                            .and_then(|file| file.bitrate_kbps)
                            .and_then(|kbps| u32::try_from(kbps).ok()),
                        supplier: file.and_then(|file| FileOrigin::of_row(file).supplier),
                        copy,
                    }
                })
                .collect(),
        ))
    }

    /// Up to `limit` editions with a pending copy on one of `destinations`
    /// whose next attempt is due at `now`, soonest due first, each named
    /// once. A copy on a destination not in `destinations` (one no longer
    /// deployed) is not due anywhere.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn due_copy_editions(
        &self,
        now: DateTime<Utc>,
        destinations: &[String],
        limit: u64,
    ) -> Result<Vec<String>> {
        if destinations.is_empty() {
            return Ok(Vec::new());
        }
        // `next_attempt_at` is set on every row the filter keeps.
        let rows = super::keyset::read_keyset_limit(
            self,
            edition_copies::Entity::find()
                .filter(edition_copies::Column::State.eq(CopyState::Pending.as_str()))
                .filter(edition_copies::Column::NextAttemptAt.lte(stored_time(now)))
                .filter(edition_copies::Column::Destination.is_in(destinations.iter().cloned())),
            &[
                edition_copies::Column::NextAttemptAt,
                edition_copies::Column::EditionId,
                edition_copies::Column::Destination,
                edition_copies::Column::CopyFormat,
                edition_copies::Column::CopyQuality,
                edition_copies::Column::CopyLanguage,
            ],
            super::keyset::KeyOrder::Ascending,
            limit,
        )
        .await?;
        let mut editions: Vec<String> = Vec::with_capacity(rows.len());
        for edition in rows.into_iter().map(|row| row.edition_id) {
            if !editions.contains(&edition) {
                editions.push(edition);
            }
        }
        Ok(editions)
    }

    /// Moves the due retries of `edition_id`'s pending copies on
    /// `destinations` to their next delay from `now`, without counting an
    /// attempt: called once an acquire for them is queued, so the next
    /// pass does not queue another while that one waits. The acquire's own
    /// outcome then records the copy as usual.
    ///
    /// # Errors
    ///
    /// Returns an error when the read or a write fails.
    pub async fn defer_copy_retries(
        &self,
        edition_id: &str,
        destinations: &[String],
        now: DateTime<Utc>,
    ) -> Result<()> {
        let due = super::keyset::read_keyset(
            self,
            edition_copies::Entity::find()
                .filter(edition_copies::Column::EditionId.eq(edition_id))
                .filter(edition_copies::Column::State.eq(CopyState::Pending.as_str()))
                .filter(edition_copies::Column::NextAttemptAt.lte(stored_time(now)))
                .filter(edition_copies::Column::Destination.is_in(destinations.iter().cloned())),
            &COPY_KEY,
        )
        .await?;
        for row in due {
            let attempts = u32::try_from(row.attempts).unwrap_or(u32::MAX);
            let delay = chrono::Duration::from_std(copy_retry_delay(attempts.saturating_add(1)))
                .unwrap_or(chrono::Duration::MAX);
            edition_copies::Entity::update_many()
                .col_expr(
                    edition_copies::Column::NextAttemptAt,
                    sea_orm::sea_query::Expr::value(stored_time(now + delay)),
                )
                .col_expr(
                    edition_copies::Column::WriteId,
                    sea_orm::sea_query::Expr::value(new_write_id()),
                )
                .filter(edition_copies::Column::EditionId.eq(edition_id))
                .filter(edition_copies::Column::Destination.eq(row.destination))
                .filter(edition_copies::Column::CopyFormat.eq(row.copy_format))
                .filter(edition_copies::Column::CopyQuality.eq(row.copy_quality))
                .filter(edition_copies::Column::CopyLanguage.eq(row.copy_language))
                .filter(edition_copies::Column::State.eq(CopyState::Pending.as_str()))
                .exec(self.db())
                .await
                .map_err(LibraryError::Orm)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{sqlite, Profile};

    #[test]
    fn retries_back_off_to_a_day() {
        assert_eq!(copy_retry_delay(1), COPY_RETRY_BASE_DELAY);
        assert_eq!(copy_retry_delay(2), COPY_RETRY_BASE_DELAY * 2);
        assert_eq!(copy_retry_delay(3), COPY_RETRY_BASE_DELAY * 4);
        assert_eq!(copy_retry_delay(40), COPY_RETRY_MAX_DELAY);
        assert_eq!(copy_retry_delay(0), COPY_RETRY_BASE_DELAY);
    }

    #[test]
    fn states_round_trip_and_say_when_to_write() {
        for state in CopyState::ALL {
            assert_eq!(CopyState::parse(state.as_str()), Some(state));
        }
        assert_eq!(CopyState::parse("lost"), None);
        let now = Utc::now();
        let copy = |state, next_attempt_at| EditionCopy {
            edition_id: "e".into(),
            destination: "d".into(),
            state,
            storage_key: None,
            attempts: 1,
            next_attempt_at,
            last_error: None,
            label: CopyLabel::default(),
            write_id: String::new(),
        };
        assert!(!copy(CopyState::Stored, None).wants_attempt(now));
        assert!(!copy(CopyState::Failed, None).wants_attempt(now));
        assert!(!copy(CopyState::Missing, None).wants_attempt(now));
        assert!(copy(CopyState::Pending, None).wants_attempt(now));
        assert!(copy(CopyState::Pending, Some(now)).wants_attempt(now));
        assert!(
            !copy(CopyState::Pending, Some(now + chrono::Duration::seconds(1))).wants_attempt(now)
        );
    }

    /// An edition `store` holds, created through a minimal title.
    async fn edition(store: &LibraryStore, product_id: &str) -> String {
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let book = crate::NewBook::minimal(product_id, "user-1", "us", "Title");
        store.upsert_book(&book).await.unwrap();
        store
            .acquire_titles_named(None, product_id)
            .await
            .unwrap()
            .remove(0)
            .edition_id
    }

    /// A copy is stored, fails into pending with a growing delay, keeps its
    /// stored key, turns failed at the limit, and is stored again; due
    /// editions are listed once each. Runs under every database test
    /// profile.
    #[tokio::test]
    async fn a_copy_moves_between_stored_pending_and_failed() {
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store().clone();
            let one = edition(&store, "B00ONE0001").await;
            let two = edition(&store, "B00TWO0002").await;
            let now = Utc::now();
            let dests = vec!["local".to_owned(), "s3".to_owned()];

            store
                .set_copy_stored(&one, "local", &crate::CopyLabel::default(), "A/One.m4b")
                .await
                .unwrap();
            let first = store
                .set_copy_pending(&one, "s3", &crate::CopyLabel::default(), "bucket offline", now)
                .await
                .unwrap();
            assert_eq!(first, CopyState::Pending);
            assert_eq!(
                store
                    .set_copy_pending(&one, "local", &crate::CopyLabel::default(), "disk full", now)
                    .await
                    .unwrap(),
                CopyState::Pending
            );

            let copies = store
                .copies_of_editions(&[one.clone(), two.clone()])
                .await
                .unwrap();
            assert_eq!(copies.len(), 2, "{profile:?}");
            let local = &copies[0];
            assert_eq!(local.destination, "local");
            assert_eq!(local.state, CopyState::Pending);
            assert_eq!(
                local.storage_key.as_deref(),
                Some("A/One.m4b"),
                "the stored key is kept"
            );
            let s3 = &copies[1];
            assert_eq!(s3.attempts, 1);
            assert_eq!(s3.last_error.as_deref(), Some("bucket offline"));
            assert!(!s3.wants_attempt(now));
            assert!(
                s3.wants_attempt(now + chrono::Duration::from_std(COPY_RETRY_BASE_DELAY).unwrap())
            );

            assert!(store
                .due_copy_editions(now, &dests, 10)
                .await
                .unwrap()
                .is_empty());
            let later = now + chrono::Duration::days(2);
            assert_eq!(
                store.due_copy_editions(later, &dests, 10).await.unwrap(),
                vec![one.clone()]
            );
            let only_s3 = vec!["s3".to_owned()];
            assert_eq!(
                store.due_copy_editions(later, &only_s3, 10).await.unwrap(),
                vec![one.clone()]
            );
            assert!(store
                .due_copy_editions(later, &["nas".to_owned()], 10)
                .await
                .unwrap()
                .is_empty());
            // Once an acquire is queued for them, the retries are not due
            // again until another delay has passed, and no attempt is
            // counted.
            store
                .defer_copy_retries(&one, &only_s3, later)
                .await
                .unwrap();
            assert!(store
                .due_copy_editions(later, &only_s3, 10)
                .await
                .unwrap()
                .is_empty());
            let deferred = store
                .copies_of_editions(std::slice::from_ref(&one))
                .await
                .unwrap();
            assert_eq!(
                deferred
                    .iter()
                    .find(|c| c.destination == "s3")
                    .unwrap()
                    .attempts,
                1
            );

            for _ in 1..MAX_COPY_ATTEMPTS {
                store
                    .set_copy_pending(&one, "s3", &crate::CopyLabel::default(), "bucket offline", now)
                    .await
                    .unwrap();
            }
            let copies = store
                .copies_of_editions(std::slice::from_ref(&one))
                .await
                .unwrap();
            let s3 = copies.iter().find(|c| c.destination == "s3").unwrap();
            assert_eq!(s3.state, CopyState::Failed, "{profile:?}");
            assert_eq!(s3.next_attempt_at, None);

            store
                .set_copy_stored(&one, "s3", &crate::CopyLabel::default(), "library/one.m4b")
                .await
                .unwrap();
            let copies = store
                .copies_of_editions(std::slice::from_ref(&one))
                .await
                .unwrap();
            let s3 = copies.iter().find(|c| c.destination == "s3").unwrap();
            assert_eq!(s3.state, CopyState::Stored);
            assert_eq!(s3.attempts, 0);
            assert_eq!(s3.last_error, None);
            assert_eq!(
                kit.refused_begins(),
                0,
                "{profile:?} took an interactive transaction"
            );
        }
    }

    /// An edition with audio file rows and no copies gets a stored copy per
    /// destination its audio is on, keyed by its first audio file there,
    /// in one multi-row insert; existing copies are kept. Runs under every
    /// database test profile.
    #[tokio::test]
    async fn copies_are_recorded_from_an_editions_audio_files() {
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store().clone();
            let one = edition(&store, "B00ONE0001").await;
            let owner = crate::FileOwner::Edition(one.clone());
            for (destination, key, role) in [
                ("local", "A/One.m4b", FileRole::Audio),
                ("local", "A/Two.m4b", FileRole::Audio),
                ("local", "A/One.jpg", FileRole::Cover),
                ("s3", "lib/one.m4b", FileRole::Audio),
                ("nas", "One/One.m4b", FileRole::Audio),
            ] {
                assert!(store
                    .record_edition_file(destination, key, &owner, role)
                    .await
                    .unwrap());
            }
            let now = Utc::now();
            store
                .set_copy_pending(&one, "nas", &crate::CopyLabel::default(), "offline", now)
                .await
                .unwrap();

            assert_eq!(
                store.record_copies_from_files(&one).await.unwrap(),
                2,
                "{profile:?}"
            );
            assert_eq!(store.record_copies_from_files(&one).await.unwrap(), 0);
            let copies = store
                .copies_of_editions(std::slice::from_ref(&one))
                .await
                .unwrap();
            let summary: Vec<(&str, CopyState, Option<&str>)> = copies
                .iter()
                .map(|c| (c.destination.as_str(), c.state, c.storage_key.as_deref()))
                .collect();
            assert_eq!(
                summary,
                vec![
                    ("local", CopyState::Stored, Some("A/One.m4b")),
                    ("nas", CopyState::Pending, None),
                    ("s3", CopyState::Stored, Some("lib/one.m4b")),
                ]
            );
            assert_eq!(kit.refused_begins(), 0, "{profile:?}");
        }
    }

    /// An output copy, from its two words.
    fn copy(format: &str, quality: &str) -> CopyLabel {
        CopyLabel::from_columns(format, quality, "").expect("a known copy")
    }

    /// What tests compare of `edition`'s copies: destination, label
    /// columns, state and key.
    async fn summary(
        store: &LibraryStore,
        edition: &str,
    ) -> Vec<(String, String, CopyState, Option<String>)> {
        store
            .copies_of_editions(&[edition.to_owned()])
            .await
            .unwrap()
            .into_iter()
            .map(|row| {
                (
                    row.destination,
                    row.label.columns().join("/"),
                    row.state,
                    row.storage_key,
                )
            })
            .collect()
    }

    #[test]
    fn labels_are_spelled_as_the_files_are() {
        let m4b = OutputCopy {
            format: CopyFormat::M4b,
            quality: CopyQuality::ORIGINAL,
        };
        let label = CopyLabel::new(Some(m4b.clone()), Some(" EN "));
        assert_eq!(label.language(), Some("en"));
        assert_eq!(label.columns(), ["m4b", "original", "en"]);
        assert_eq!(label.to_string(), "m4b:original (en)");
        assert_eq!(copy("mp3", "64k").to_string(), "mp3:64k");
        assert_eq!(CopyLabel::default().to_string(), "unnamed");
        assert_eq!(
            CopyLabel::from_columns("m4b", "original", "en"),
            Some(label.clone())
        );
        assert_eq!(CopyLabel::new(None, Some("en")), CopyLabel::default());
        assert_eq!(CopyLabel::new(Some(m4b), Some(" ")).language(), None);
        assert_eq!(
            CopyLabel::from_columns("", "", ""),
            Some(CopyLabel::default())
        );
        assert_eq!(CopyLabel::from_columns("wav", "original", ""), None);
        assert!(label.may_be(&CopyLabel::default()));
        assert!(!label.may_be(&copy("m4b", "original")));
    }

    /// Each copy on a destination has its own state, retries and key, and a
    /// copy no longer made is forgotten only as it was read.
    #[tokio::test]
    async fn copies_on_one_destination_are_tracked_apart() {
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store().clone();
            let one = edition(&store, "B00ONE0001").await;
            let (main, extra) = (copy("m4b", "original"), copy("mp3", "64k"));
            let english = CopyLabel::new(extra.copy().cloned(), Some("en"));
            let now = Utc::now();
            store
                .set_copy_stored(&one, "local", &main, "A/One.m4b")
                .await
                .unwrap();
            store
                .set_copy_pending(&one, "local", &extra, "disk full", now)
                .await
                .unwrap();
            store
                .set_copy_pending(&one, "local", &english, "disk full", now)
                .await
                .unwrap();
            let row = |label: &CopyLabel, state, key: Option<&str>| {
                (
                    "local".to_owned(),
                    label.columns().join("/"),
                    state,
                    key.map(ToOwned::to_owned),
                )
            };
            let name = profile.name();
            assert_eq!(
                summary(&store, &one).await,
                vec![
                    row(&main, CopyState::Stored, Some("A/One.m4b")),
                    row(&extra, CopyState::Pending, None),
                    row(&english, CopyState::Pending, None),
                ],
                "{name}"
            );
            // One edition, however many of its copies are due.
            let later = now + chrono::Duration::hours(1);
            let here = ["local".to_owned()];
            assert_eq!(
                store.due_copy_editions(later, &here, 10).await.unwrap(),
                vec![one.clone()],
                "{name}"
            );
            store.defer_copy_retries(&one, &here, later).await.unwrap();
            assert_eq!(
                store.due_copy_editions(later, &here, 10).await.unwrap(),
                Vec::<String>::new(),
                "{name}: every due copy waits"
            );

            store
                .set_copy_stored(&one, "local", &extra, "A/One.mp3")
                .await
                .unwrap();
            let read = store.copies_of_editions(std::slice::from_ref(&one)).await.unwrap();
            let stale = read[2].clone();
            store
                .set_copy_pending(&one, "local", &english, "disk full", now)
                .await
                .unwrap();
            assert!(!store.forget_copy(&stale).await.unwrap(), "{name}");
            let read = store.copies_of_editions(std::slice::from_ref(&one)).await.unwrap();
            assert_eq!(read[2].attempts, 2, "{name}");
            assert!(store.forget_copy(&read[2]).await.unwrap(), "{name}");
            assert_eq!(
                summary(&store, &one).await,
                vec![
                    row(&main, CopyState::Stored, Some("A/One.m4b")),
                    row(&extra, CopyState::Stored, Some("A/One.mp3")),
                ],
                "{name}"
            );
            assert_eq!(kit.refused_begins(), 0, "{name}");
        }
    }

    /// A key recorded before its copy was known becomes the named copy's:
    /// no second row stays behind for the same file.
    #[tokio::test]
    async fn a_key_belongs_to_one_copy() {
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store().clone();
            let one = edition(&store, "B00ONE0001").await;
            let name = profile.name();
            let main = copy("m4b", "original");
            let unnamed = CopyLabel::default();
            let stored = |label: &CopyLabel| {
                vec![(
                    "local".to_owned(),
                    label.columns().join("/"),
                    CopyState::Stored,
                    Some("A/One.m4b".to_owned()),
                )]
            };
            for label in [&unnamed, &main, &main] {
                store
                    .set_copy_stored(&one, "local", label, "A/One.m4b")
                    .await
                    .unwrap();
                assert_eq!(summary(&store, &one).await, stored(label), "{name}");
            }
            // Again with both rows there.
            store
                .set_copy_stored(&one, "local", &main, "A/Two.m4b")
                .await
                .unwrap();
            store
                .set_copy_stored(&one, "local", &unnamed, "A/One.m4b")
                .await
                .unwrap();
            assert_eq!(summary(&store, &one).await.len(), 2, "{name}");
            store
                .set_copy_stored(&one, "local", &main, "A/One.m4b")
                .await
                .unwrap();
            assert_eq!(summary(&store, &one).await, stored(&main), "{name}");
            assert_eq!(kit.refused_begins(), 0, "{name}");
        }
    }

    /// Files recorded for several copies give each its own row.
    #[tokio::test]
    async fn recorded_files_give_each_copy_a_row() {
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store().clone();
            let one = edition(&store, "B00ONE0001").await;
            let owner = crate::FileOwner::Edition(one.clone());
            let writer = crate::AcquireWriter::for_run();
            let extra = copy("mp3", "64k");
            for (key, label, language) in [
                ("A/One.m4b", copy("m4b", "original"), None),
                ("A/One [en].mp3", extra.clone(), Some("en")),
                ("A/One [fr].mp3", extra, Some("fr")),
            ] {
                store
                    .record_run_edition_file(
                        "local",
                        key,
                        &owner,
                        FileRole::Audio,
                        label.copy(),
                        language,
                        None,
                        &writer,
                    )
                    .await
                    .unwrap();
            }
            assert_eq!(store.record_copies_from_files(&one).await.unwrap(), 3);
            assert_eq!(store.record_copies_from_files(&one).await.unwrap(), 0);
            let labels: Vec<String> = summary(&store, &one)
                .await
                .into_iter()
                .map(|(_, label, _, _)| label)
                .collect();
            assert_eq!(
                labels,
                ["m4b/original/", "mp3/64k/en", "mp3/64k/fr"],
                "{}",
                profile.name()
            );
        }
    }
}
