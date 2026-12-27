//! Acoustic fingerprints of stored audio files
//! (`docs/adr/audio-fingerprints.md`).
//!
//! The print itself is computed by the `file_fingerprint` job from the
//! media worker's decoded audio (`bookclerk_fingerprint`); this module only
//! stores and reads it. A print is its segments (at most
//! [`MAX_PRINT_SEGMENT_BYTES`] each, opaque here) and one row that says
//! they are complete. The segments are written first, in batches small
//! enough for any database plugin, and the row last, so a print a reader
//! can see is whole; a write that stops part way leaves segments the next
//! write replaces.
//!
//! A print describes the bytes that stood at its key when it was made:
//! every write names the file row's `written_at` and lands only while the
//! row still carries it, and a read returns a print only while they match.

use sea_orm::sea_query::{Expr, Query};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::edition_files::{stale_write_before, FileOwner, FileRole};
use super::{now_str, LibraryStore};
use crate::entities::{
    edition_file_fingerprint_segments as segments, edition_file_fingerprints as prints,
    edition_files,
};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;

/// The audio stream of a file a print is of: the first, the one the
/// decoder opens.
pub(super) const FIRST_STREAM: i64 = 0;

/// Most bytes one stored segment may hold: the worst case of a
/// 2,048-hash segment in Chromaprint's compressed encoding. A database
/// plugin counts a cell as it is encoded on the wire, a third larger, and
/// this stays under the 64 KiB every plugin accepts in one cell.
pub const MAX_PRINT_SEGMENT_BYTES: usize = 25_348;

/// Most segments one print may have: about 577 hours of audio.
pub const MAX_PRINT_SEGMENTS: usize = 8192;

/// Most segment bytes one write batch carries, so a batch stays under the
/// smallest request a database plugin accepts (256 KiB) once encoded, with
/// room for its statements.
const SEGMENT_BATCH_BYTES: usize = 120 * 1024;

/// Most segments one write batch carries.
const SEGMENT_BATCH_ROWS: usize = 32;

/// Longest algorithm name stored, in bytes.
const MAX_ALGORITHM_BYTES: usize = 32;

/// An audio file with no current print, from
/// [`LibraryStore::unprinted_audio_files`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnprintedFile {
    /// Output destination id.
    pub destination: String,
    /// Storage key on that destination.
    pub storage_key: String,
    /// The edition the file belongs to.
    pub owner: FileOwner,
    /// When the file at the key was last written (RFC 3339). A print is
    /// stored only while the row still carries this stamp.
    pub written_at: String,
}

/// A print to store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewFilePrint<'a> {
    /// How it was made (`chromaprint-1`).
    pub algorithm: &'a str,
    /// Number of hashes in all segments together; at least one.
    pub hashes: u64,
    /// Length of the audio it covers, in milliseconds.
    pub duration_ms: u64,
    /// Lowercase hex SHA-256 that names the print.
    pub digest: &'a str,
    /// The encoded segments, in order; at least one, each of 1 to
    /// [`MAX_PRINT_SEGMENT_BYTES`] bytes.
    pub segments: &'a [Vec<u8>],
}

impl NewFilePrint<'_> {
    /// Whether every field is in the range the tables accept.
    fn is_well_formed(&self) -> bool {
        is_algorithm(self.algorithm)
            && self.hashes > 0
            && i64::try_from(self.hashes).is_ok()
            && i64::try_from(self.duration_ms).is_ok()
            && is_sha256_hex(self.digest)
            && (1..=MAX_PRINT_SEGMENTS).contains(&self.segments.len())
            && self
                .segments
                .iter()
                .all(|segment| (1..=MAX_PRINT_SEGMENT_BYTES).contains(&segment.len()))
    }
}

/// A stored print, read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePrint {
    /// How it was made.
    pub algorithm: String,
    /// Number of hashes in all segments together.
    pub hashes: u64,
    /// Length of the audio it covers, in milliseconds.
    pub duration_ms: u64,
    /// Lowercase hex SHA-256 that names the print.
    pub digest: String,
    /// The encoded segments, in order.
    pub segments: Vec<Vec<u8>>,
    /// When it was computed (RFC 3339).
    pub computed_at: String,
}

/// What the library knows of a file's fingerprint
/// ([`LibraryStore::file_fingerprint`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilePrintState {
    /// No print of the bytes at the key: never made, made of bytes since
    /// replaced, or its segments are incomplete.
    Missing,
    /// The audio could not be decoded when the walk tried.
    Unreadable,
    /// The print.
    Stored(FilePrint),
}

/// Whether `text` is a lowercase hex SHA-256 digest.
fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Whether `text` is an algorithm name: 1 to [`MAX_ALGORITHM_BYTES`] of
/// lowercase letters, digits and hyphens.
fn is_algorithm(text: &str) -> bool {
    (1..=MAX_ALGORITHM_BYTES).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// The condition, with its values, that the file row at a key still
/// carries `written_at`.
fn still_written(file: &UnprintedFile) -> (&'static str, Vec<bookclerk_plugin_abi::DbValue>) {
    (
        "EXISTS (SELECT 1 FROM edition_files WHERE destination = ? AND storage_key = ? \
         AND written_at = ?)",
        vec![
            batch::text(&file.destination),
            batch::text(&file.storage_key),
            batch::text(&file.written_at),
        ],
    )
}

impl LibraryStore {
    /// One page of probed audio files (primary, parts and chapters) on
    /// `destinations` that have no print made with `algorithm` of the
    /// bytes now at their key. In `(destination, storage_key)` order,
    /// after `after`.
    ///
    /// A file the walk found unreadable has a row and is not listed again
    /// until it is rewritten.
    ///
    /// # Arguments
    ///
    /// * `destinations` - Destination ids whose files the caller can read.
    /// * `algorithm` - The algorithm prints are made with now; a print of
    ///   another counts as none.
    /// * `written_before` - Only rows last written before this RFC 3339
    ///   time, so a file still being written is left alone.
    /// * `after` - The last `(destination, storage_key)` of the previous
    ///   page; `None` to start.
    /// * `limit` - Most rows to return, further capped at the database's
    ///   result-row limit.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn unprinted_audio_files(
        &self,
        destinations: &[String],
        algorithm: &str,
        written_before: &str,
        after: Option<(&str, &str)>,
        limit: u64,
    ) -> Result<Vec<UnprintedFile>> {
        if destinations.is_empty() {
            return Ok(Vec::new());
        }
        let current = {
            // In scope here only: its `max` and `min` would shadow the integers'.
            use sea_orm::sea_query::ExprTrait as _;
            Query::select()
            .expr(Expr::val(1))
            .from(prints::Entity)
            .and_where(
                Expr::col((prints::Entity, prints::Column::Destination))
                    .equals((edition_files::Entity, edition_files::Column::Destination)),
            )
            .and_where(
                Expr::col((prints::Entity, prints::Column::StorageKey))
                    .equals((edition_files::Entity, edition_files::Column::StorageKey)),
            )
            .and_where(
                Expr::col((prints::Entity, prints::Column::WrittenAt))
                    .equals((edition_files::Entity, edition_files::Column::WrittenAt)),
            )
            .and_where(Expr::col((prints::Entity, prints::Column::StreamIndex)).eq(FIRST_STREAM))
            .and_where(Expr::col((prints::Entity, prints::Column::Algorithm)).eq(algorithm))
            .to_owned()
        };
        let unprinted = {
            use sea_orm::sea_query::ExprTrait as _;
            Expr::exists(current).not()
        };
        let mut query = edition_files::Entity::find()
            .filter(edition_files::Column::Destination.is_in(destinations.iter().cloned()))
            .filter(edition_files::Column::ProbedAt.is_not_null())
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
            .filter(unprinted)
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
                Some(UnprintedFile {
                    owner: FileOwner::from_row(&row.owner_kind, row.owner_id)?,
                    destination: row.destination,
                    storage_key: row.storage_key,
                    written_at: row.written_at,
                })
            })
            .collect())
    }

    /// Stores `print` as the fingerprint of `file`, replacing any earlier
    /// one of the key.
    ///
    /// The earlier print goes first, then the segments in batches, then
    /// the row that makes the print readable. Each write lands only while
    /// the file row still carries `file.written_at`, and the last also
    /// only when every segment is there, so a file replaced meanwhile, or
    /// a second writer of the same key, leaves no print rather than a
    /// wrong one.
    ///
    /// # Returns
    ///
    /// `true` when the print is stored and readable.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when `print` is not well formed;
    /// otherwise the database error.
    pub async fn store_file_fingerprint(
        &self,
        file: &UnprintedFile,
        print: &NewFilePrint<'_>,
    ) -> Result<bool> {
        if !print.is_well_formed() {
            return Err(LibraryError::Invalid(
                "a fingerprint has a malformed algorithm, digest, count or segment".to_string(),
            ));
        }
        let write = uuid::Uuid::new_v4();
        self.clear_file_fingerprint(file, &write).await?;
        let mut seq = 0_i64;
        let mut pending = print.segments;
        let mut round = 0_u32;
        while !pending.is_empty() {
            let mut bytes = 0;
            let take = pending
                .iter()
                .take(SEGMENT_BATCH_ROWS)
                .take_while(|segment| {
                    bytes += segment.len();
                    bytes <= SEGMENT_BATCH_BYTES
                })
                .count()
                .max(1);
            let (now, later) = pending.split_at(take.min(pending.len()));
            let mut statements = Vec::with_capacity(now.len());
            for segment in now {
                let (guard, guard_values) = still_written(file);
                let mut values = vec![
                    batch::text(&file.destination),
                    batch::text(&file.storage_key),
                    batch::int(FIRST_STREAM),
                    batch::int(seq),
                    batch::blob(segment),
                ];
                values.extend(guard_values);
                statements.push(batch::exec(
                    &format!(
                        "INSERT INTO edition_file_fingerprint_segments \
                         (destination, storage_key, stream_index, seq, data) \
                         SELECT ?, ?, ?, ?, ? WHERE {guard}"
                    ),
                    values,
                ));
                seq += 1;
            }
            self.execute_host_batch(batch::request(
                &format!("file-fingerprint-{write}-{round}"),
                statements,
            ))
            .await?;
            round += 1;
            pending = later;
        }
        let (guard, guard_values) = still_written(file);
        let mut values = vec![
            batch::text(&file.destination),
            batch::text(&file.storage_key),
            batch::int(FIRST_STREAM),
            batch::text(&file.written_at),
            batch::text(print.algorithm),
            batch::int(i64::try_from(print.hashes).unwrap_or(i64::MAX)),
            batch::int(seq),
            batch::int(i64::try_from(print.duration_ms).unwrap_or(i64::MAX)),
            batch::text(print.digest),
            batch::text(&now_str()),
        ];
        values.extend(guard_values);
        values.extend([
            batch::text(&file.destination),
            batch::text(&file.storage_key),
            batch::int(FIRST_STREAM),
            batch::int(seq),
        ]);
        let reply = self
            .execute_host_batch(batch::request(
                &format!("file-fingerprint-{write}-row"),
                vec![batch::exec(
                    &format!(
                        "INSERT INTO edition_file_fingerprints \
                         (destination, storage_key, stream_index, written_at, algorithm, status, \
                         hashes, segments, duration_ms, digest, computed_at) \
                         SELECT ?, ?, ?, ?, ?, 'ok', ?, ?, ?, ?, ? WHERE {guard} \
                         AND (SELECT COUNT(*) FROM edition_file_fingerprint_segments \
                         WHERE destination = ? AND storage_key = ? AND stream_index = ?) = ?"
                    ),
                    values,
                )],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) > 0)
    }

    /// Records that the audio of `file` could not be decoded, so the walk
    /// does not read it again until the file is rewritten. Replaces any
    /// earlier print of the key.
    ///
    /// # Arguments
    ///
    /// * `file` - The file, as the walk read it.
    /// * `algorithm` - The algorithm the walk makes prints with.
    ///
    /// # Returns
    ///
    /// `true` when the row is stored; `false` when the file was rewritten
    /// meanwhile.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for a malformed algorithm name; otherwise
    /// the database error.
    pub async fn mark_file_fingerprint_unreadable(
        &self,
        file: &UnprintedFile,
        algorithm: &str,
    ) -> Result<bool> {
        if !is_algorithm(algorithm) {
            return Err(LibraryError::Invalid(
                "a fingerprint has a malformed algorithm".to_string(),
            ));
        }
        let write = uuid::Uuid::new_v4();
        self.clear_file_fingerprint(file, &write).await?;
        let (guard, guard_values) = still_written(file);
        let mut values = vec![
            batch::text(&file.destination),
            batch::text(&file.storage_key),
            batch::int(FIRST_STREAM),
            batch::text(&file.written_at),
            batch::text(algorithm),
            batch::text(&now_str()),
        ];
        values.extend(guard_values);
        let reply = self
            .execute_host_batch(batch::request(
                &format!("file-fingerprint-{write}-row"),
                vec![batch::exec(
                    &format!(
                        "INSERT INTO edition_file_fingerprints \
                         (destination, storage_key, stream_index, written_at, algorithm, status, \
                         hashes, segments, duration_ms, digest, computed_at) \
                         SELECT ?, ?, ?, ?, ?, 'unreadable', 0, 0, 0, '', ? WHERE {guard}"
                    ),
                    values,
                )],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) > 0)
    }

    /// Removes the print of `file`'s key and its segments, in one batch,
    /// while the file row still carries the `written_at` the walk read: a
    /// late write for bytes since replaced leaves the newer print alone.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn clear_file_fingerprint(&self, file: &UnprintedFile, write: &uuid::Uuid) -> Result<()> {
        let (guard, guard_values) = still_written(file);
        let key = || {
            let mut values = vec![
                batch::text(&file.destination),
                batch::text(&file.storage_key),
                batch::int(FIRST_STREAM),
            ];
            values.extend(guard_values.iter().cloned());
            values
        };
        self.execute_host_batch(batch::request(
            &format!("file-fingerprint-{write}-clear"),
            vec![
                batch::exec(
                    &format!(
                        "DELETE FROM edition_file_fingerprints \
                         WHERE destination = ? AND storage_key = ? AND stream_index = ? \
                         AND {guard}"
                    ),
                    key(),
                ),
                batch::exec(
                    &format!(
                        "DELETE FROM edition_file_fingerprint_segments \
                         WHERE destination = ? AND storage_key = ? AND stream_index = ? \
                         AND {guard}"
                    ),
                    key(),
                ),
            ],
        ))
        .await?;
        Ok(())
    }

    /// The fingerprint of the bytes now at `key` on `destination`.
    ///
    /// # Returns
    ///
    /// [`FilePrintState::Missing`] when there is no row, the key is
    /// unrecorded, the file was rewritten since the print was made, the
    /// segments read do not match the row's count, or the print was
    /// replaced while its segments were read.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub async fn file_fingerprint(&self, destination: &str, key: &str) -> Result<FilePrintState> {
        let Some(row) = prints::Entity::find_by_id((
            destination.to_owned(),
            key.to_owned(),
            FIRST_STREAM,
        ))
        .one(self.db())
        .await
        .map_err(LibraryError::Orm)?
        else {
            return Ok(FilePrintState::Missing);
        };
        let file = edition_files::Entity::find_by_id((destination.to_owned(), key.to_owned()))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        if file.is_none_or(|file| file.written_at != row.written_at) {
            return Ok(FilePrintState::Missing);
        }
        if row.status != "ok" {
            return Ok(FilePrintState::Unreadable);
        }
        let (Ok(hashes), Ok(duration_ms), Ok(count)) = (
            u64::try_from(row.hashes),
            u64::try_from(row.duration_ms),
            usize::try_from(row.segments),
        ) else {
            return Ok(FilePrintState::Missing);
        };
        let mut parts: Vec<Vec<u8>> = Vec::with_capacity(count.min(MAX_PRINT_SEGMENTS));
        // Segments are read a few at a time: a page of them must fit the
        // smallest inline reply a database plugin gives (128 KiB).
        let page = 2_u64;
        loop {
            let from = i64::try_from(parts.len()).unwrap_or(i64::MAX);
            let rows = segments::Entity::find()
                .filter(segments::Column::Destination.eq(destination))
                .filter(segments::Column::StorageKey.eq(key))
                .filter(segments::Column::StreamIndex.eq(FIRST_STREAM))
                .filter(segments::Column::Seq.gte(from))
                .order_by_asc(segments::Column::Seq)
                .limit(page)
                .all(self.db())
                .await
                .map_err(LibraryError::Orm)?;
            let read = rows.len();
            for row in rows {
                if usize::try_from(row.seq).ok() != Some(parts.len()) {
                    return Ok(FilePrintState::Missing);
                }
                parts.push(row.data);
            }
            if read < usize::try_from(page).unwrap_or(usize::MAX) || parts.len() > count {
                break;
            }
        }
        if parts.len() != count {
            return Ok(FilePrintState::Missing);
        }
        // The segments were read over several statements. A print stored
        // meanwhile replaces them under the same key, so they belong to
        // `row` only if the row still stands as it was read.
        let still = prints::Entity::find_by_id((destination.to_owned(), key.to_owned(), FIRST_STREAM))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        if still.as_ref() != Some(&row) {
            return Ok(FilePrintState::Missing);
        }
        Ok(FilePrintState::Stored(FilePrint {
            algorithm: row.algorithm,
            hashes,
            duration_ms,
            digest: row.digest,
            segments: parts,
            computed_at: row.computed_at,
        }))
    }
}
