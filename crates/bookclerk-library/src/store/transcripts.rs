//! Transcripts of stored audio (`docs/adr/transcripts.md`).
//!
//! The text is written by the `transcribe` job into a file beside each
//! audio file; this module only records which files were listened to and
//! reads that back. A transcript is made of one copy of an edition at a
//! time. Every audio file of the copy gets a row, written in batches
//! small enough for any database plugin under one write id, and the rows
//! are made readable together by the last statement, so a transcript a
//! reader can see names every file of its copy.
//!
//! A row describes the bytes that stood at its key when they were read:
//! each is written only while the file row still carries the `written_at`
//! the job read, and it leaves with the file row.

use bookclerk_transcript::plan::Mode;
use sea_orm::sea_query::{Expr, Query};
use sea_orm::{
    ColumnTrait, Condition, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
};

use super::edition_files::{stale_write_before, FileRole};
use super::vectors::{VectorSpace, VECTOR_KIND_SECTION, VECTOR_KIND_TRANSCRIPT};
use super::{now_str, LibraryStore};
use crate::column_read::SelectColumnExt;
use crate::entities::{
    contributors, credits, edition_file_transcripts as transcripts, edition_files,
    edition_transcript_requests as requests, editions, embeddings, expressions, series,
    series_entries, works,
};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;

/// Most audio files one transcript may name: more than any copy split by
/// chapter has.
pub const MAX_TRANSCRIPT_FILES: usize = 4096;

/// Most rows one write batch carries, so a batch stays well under the
/// smallest request a database plugin accepts.
const ROW_BATCH: usize = 16;

/// Longest model name stored, in bytes: the most a full model name has.
const MAX_MODEL_BYTES: usize = 192;

/// Longest revision stored, in bytes: the most a model may list.
const MAX_REVISION_BYTES: usize = 128;

/// Most names [`LibraryStore::edition_spoken_names`] reads of each kind.
const MAX_NAMES_OF_A_KIND: u64 = 32;

/// What the job made of one audio file of a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewFileTranscript {
    /// Output destination id of the audio file.
    pub destination: String,
    /// Storage key of the audio file on that destination.
    pub storage_key: String,
    /// The audio file row's `written_at` when the job read it (RFC 3339).
    pub written_at: String,
    /// Storage key of the transcript file on the same destination; empty
    /// when the file has none (nothing was said in what was listened to,
    /// or the copy is unreadable).
    pub transcript_key: String,
    /// Where the file starts in the copy's running time, in milliseconds.
    pub offset_ms: u64,
    /// The file's length, in milliseconds.
    pub duration_ms: u64,
    /// How much of the file was listened to, in milliseconds.
    pub covered_ms: u64,
    /// Words written for the file.
    pub words: u64,
}

/// A transcript of one copy of an edition, to store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewCopyTranscript<'a> {
    /// The edition the copy is of.
    pub edition_id: &'a str,
    /// Whether the copy was sampled or listened to whole.
    pub mode: Mode,
    /// Whether the audio could be decoded. An unreadable copy is recorded
    /// so the walk does not read it again.
    pub readable: bool,
    /// Full name of the model that wrote the text
    /// (`@<plugin id>/<model id>`): one line of at most 192 bytes.
    pub model: &'a str,
    /// The model's revision: at most 128 bytes of printable ASCII.
    pub revision: &'a str,
    /// Every audio file of the copy, in playing order; 1 to
    /// [`MAX_TRANSCRIPT_FILES`].
    pub files: &'a [NewFileTranscript],
}

impl NewCopyTranscript<'_> {
    /// Whether every field is in the range the table accepts.
    fn is_well_formed(&self) -> bool {
        let line = |text: &str, most: usize| {
            text.len() <= most && !text.chars().any(char::is_control)
        };
        !self.edition_id.is_empty()
            && line(self.model, MAX_MODEL_BYTES)
            && line(self.revision, MAX_REVISION_BYTES)
            && (1..=MAX_TRANSCRIPT_FILES).contains(&self.files.len())
            && self.files.iter().all(|file| {
                i64::try_from(file.offset_ms).is_ok()
                    && i64::try_from(file.duration_ms).is_ok()
                    && i64::try_from(file.words).is_ok()
                    && file.covered_ms <= file.duration_ms
            })
    }
}

/// One audio file's part in a stored transcript, read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileTranscript {
    /// Output destination id of the audio file.
    pub destination: String,
    /// Storage key of the audio file.
    pub storage_key: String,
    /// Storage key of the transcript file on the same destination, when
    /// the file has one.
    pub transcript_key: Option<String>,
    /// Whether the copy was sampled or listened to whole.
    pub mode: Mode,
    /// Whether the audio could be decoded.
    pub readable: bool,
    /// Full name of the model that wrote the text.
    pub model: String,
    /// The model's revision when it wrote the text.
    pub revision: String,
    /// Where the file starts in the copy's running time, in milliseconds.
    pub offset_ms: u64,
    /// The file's length, in milliseconds.
    pub duration_ms: u64,
    /// How much of the file was listened to, in milliseconds.
    pub covered_ms: u64,
    /// Words written for the file.
    pub words: u64,
    /// Names the write that stored the copy's rows: the same for every
    /// file of one transcript, and another once the transcript is made
    /// again. The transcript's vectors carry it as their stamp.
    pub write_id: String,
    /// When the text was made (RFC 3339).
    pub computed_at: String,
}

/// A stored row as a [`FileTranscript`]; `None` for values this build
/// cannot read.
fn file_transcript(row: transcripts::Model) -> Option<FileTranscript> {
    Some(FileTranscript {
        mode: Mode::parse(&row.mode)?,
        readable: row.status == "ok",
        transcript_key: Some(row.transcript_key).filter(|key| !key.is_empty()),
        destination: row.destination,
        storage_key: row.storage_key,
        model: row.model,
        revision: row.revision,
        offset_ms: u64::try_from(row.offset_ms).ok()?,
        duration_ms: u64::try_from(row.duration_ms).ok()?,
        covered_ms: u64::try_from(row.covered_ms).ok()?,
        words: u64::try_from(row.words).ok()?,
        write_id: row.write_id,
        computed_at: row.computed_at,
    })
}

/// How often a transcript is read before a read that keeps finding the
/// rows of two writes gives up.
const GENERATION_READS: usize = 3;

/// Whether `rows` all come from one write.
fn one_write(rows: &[transcripts::Model]) -> bool {
    rows.windows(2)
        .all(|pair| pair[0].write_id == pair[1].write_id)
}

/// The write id of every transcript that stands: a subquery what was made
/// of a transcript is told from what was left by one that is gone with.
pub(super) fn standing_writes() -> sea_orm::sea_query::SelectStatement {
    Query::select()
        .column(transcripts::Column::WriteId)
        .from(transcripts::Entity)
        .and_where(transcripts::Column::Complete.eq(1))
        .to_owned()
}

/// The subquery that a complete transcript row names the edition in
/// `edition` (a column of the outer query), of `mode` when one is given.
fn has_transcript(
    edition: impl sea_orm::sea_query::IntoColumnRef,
    mode: Option<Mode>,
) -> sea_orm::sea_query::SelectStatement {
    // In scope here only: its `max` and `min` would shadow the integers'.
    use sea_orm::sea_query::ExprTrait as _;
    // The rows of the same write as the one the subquery stands on.
    let same_write = sea_orm::sea_query::Alias::new("same_write");
    let mut select = Query::select();
    select
        .expr(Expr::val(1))
        .from(transcripts::Entity)
        .and_where(Expr::col((transcripts::Entity, transcripts::Column::EditionId)).equals(edition))
        .and_where(Expr::col((transcripts::Entity, transcripts::Column::Complete)).eq(1))
        // Text of a recording still stands when its file is written
        // again; "could not be read" says nothing of the new bytes, and
        // it was said of the whole copy, so one file of it written again
        // is reason to listen to the copy again.
        .cond_where(
            Condition::any()
                .add(Expr::col((transcripts::Entity, transcripts::Column::Status)).eq("ok"))
                .add(
                    Expr::exists(
                        Query::select()
                            .expr(Expr::val(1))
                            .from_as(transcripts::Entity, same_write.clone())
                            .and_where(
                                Expr::col((same_write.clone(), transcripts::Column::WriteId))
                                    .equals((transcripts::Entity, transcripts::Column::WriteId)),
                            )
                            .and_where(
                                Expr::exists(
                                    Query::select()
                                        .expr(Expr::val(1))
                                        .from(edition_files::Entity)
                                        .and_where(
                                            Expr::col((
                                                edition_files::Entity,
                                                edition_files::Column::Destination,
                                            ))
                                            .equals((
                                                same_write.clone(),
                                                transcripts::Column::Destination,
                                            )),
                                        )
                                        .and_where(
                                            Expr::col((
                                                edition_files::Entity,
                                                edition_files::Column::StorageKey,
                                            ))
                                            .equals((
                                                same_write.clone(),
                                                transcripts::Column::StorageKey,
                                            )),
                                        )
                                        .and_where(
                                            Expr::col((
                                                edition_files::Entity,
                                                edition_files::Column::WrittenAt,
                                            ))
                                            .equals((
                                                same_write.clone(),
                                                transcripts::Column::WrittenAt,
                                            )),
                                        )
                                        .to_owned(),
                                )
                                .not(),
                            )
                            .to_owned(),
                    )
                    .not(),
                ),
        );
    if let Some(mode) = mode {
        select.and_where(Expr::col((transcripts::Entity, transcripts::Column::Mode)).eq(mode.as_str()));
    }
    select
}

impl LibraryStore {
    /// One page of the editions with probed audio on `destinations` and
    /// no transcript, in id order after `after`.
    ///
    /// An edition whose copy the job found unreadable has rows and is not
    /// listed again until its audio is written again; one with text whose
    /// audio was written again at the same keys is not listed, since the
    /// text of the same recording still stands.
    ///
    /// # Arguments
    ///
    /// * `destinations` - Destination ids whose files the caller can read.
    /// * `written_before` - Only audio last written before this RFC 3339
    ///   time, so a copy still being written is left alone.
    /// * `after` - The last edition id of the previous page; `None` to
    ///   start.
    /// * `limit` - Most ids to return, further capped at the database's
    ///   result-row limit.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn untranscribed_editions(
        &self,
        destinations: &[String],
        written_before: &str,
        after: Option<&str>,
        limit: u64,
    ) -> Result<Vec<String>> {
        if destinations.is_empty() {
            return Ok(Vec::new());
        }
        let untranscribed = {
            use sea_orm::sea_query::ExprTrait as _;
            Expr::exists(has_transcript(
                (edition_files::Entity, edition_files::Column::OwnerId),
                None,
            ))
            .not()
        };
        let mut query = edition_files::Entity::find()
            .select_only()
            .column(edition_files::Column::OwnerId)
            .distinct()
            .filter(edition_files::Column::OwnerKind.eq("edition"))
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
            .filter(untranscribed)
            .order_by_asc(edition_files::Column::OwnerId)
            .limit(limit.max(1).min(self.result_row_cap()));
        if let Some(after) = after {
            query = query.filter(edition_files::Column::OwnerId.gt(after));
        }
        query
            .into_column(edition_files::Column::OwnerId)
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)
    }

    /// One page of the editions whose transcript on `destinations` holds
    /// text and has no book vector in `space`, in id order after `after`.
    ///
    /// A transcript's vectors carry its write id as their stamp, so a
    /// transcript made again (a full one after a sample) is listed again,
    /// as is every transcript once the library's embedding model changes.
    ///
    /// # Arguments
    ///
    /// * `destinations` - Destination ids whose files the caller can read.
    /// * `space` - The space the vectors are wanted in.
    /// * `after` - The last edition id of the previous page; `None` to
    ///   start.
    /// * `limit` - Most ids to return, further capped at the database's
    ///   result-row limit.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn transcripts_without_vectors(
        &self,
        destinations: &[String],
        space: &VectorSpace,
        after: Option<&str>,
        limit: u64,
    ) -> Result<Vec<String>> {
        let embedded = Query::select()
            .column(embeddings::Column::TextHash)
            .from(embeddings::Entity)
            .and_where(embeddings::Column::TargetKind.eq(VECTOR_KIND_TRANSCRIPT))
            .and_where(embeddings::Column::Model.eq(space.model.as_str()))
            .and_where(embeddings::Column::Revision.eq(space.revision.as_str()))
            .to_owned();
        self.transcripts_outside(destinations, embedded, after, limit)
            .await
    }

    /// One page of the editions whose transcript on `destinations` holds
    /// text and whose write id `made` does not select, in id order after
    /// `after`: the transcripts something was not made of yet.
    ///
    /// # Arguments
    ///
    /// * `destinations` - Destination ids whose files the caller can read.
    /// * `made` - Selects the write ids that are done.
    /// * `after` - The last edition id of the previous page; `None` to
    ///   start.
    /// * `limit` - Most ids to return, further capped at the database's
    ///   result-row limit.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub(super) async fn transcripts_outside(
        &self,
        destinations: &[String],
        made: sea_orm::sea_query::SelectStatement,
        after: Option<&str>,
        limit: u64,
    ) -> Result<Vec<String>> {
        if destinations.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = transcripts::Entity::find()
            .select_only()
            .column(transcripts::Column::EditionId)
            .distinct()
            .filter(transcripts::Column::Complete.eq(1))
            .filter(transcripts::Column::Status.eq("ok"))
            .filter(transcripts::Column::Words.gt(0))
            .filter(transcripts::Column::Destination.is_in(destinations.iter().cloned()))
            .filter(transcripts::Column::WriteId.not_in_subquery(made))
            .order_by_asc(transcripts::Column::EditionId)
            .limit(limit.max(1).min(self.result_row_cap()));
        if let Some(after) = after {
            query = query.filter(transcripts::Column::EditionId.gt(after));
        }
        query
            .into_column(transcripts::Column::EditionId)
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)
    }

    /// Deletes the transcript vectors (book and window, every space)
    /// whose transcript no longer stands: it was made again, forgotten,
    /// or left with its audio. Answers how many it removed.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the delete fails.
    pub async fn prune_orphan_transcript_vectors(&self) -> Result<u64> {
        Ok(embeddings::Entity::delete_many()
            .filter(
                embeddings::Column::TargetKind
                    .is_in([VECTOR_KIND_TRANSCRIPT, VECTOR_KIND_SECTION]),
            )
            .filter(embeddings::Column::TextHash.not_in_subquery(standing_writes()))
            .exec(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .rows_affected)
    }

    /// One page of the editions someone asked a full transcript of that
    /// have none and have probed audio on `destinations`, in id order
    /// after `after`.
    ///
    /// # Arguments
    ///
    /// * `destinations` - Destination ids whose files the caller can read.
    /// * `after` - The last edition id of the previous page; `None` to
    ///   start.
    /// * `limit` - Most ids to return, further capped at the database's
    ///   result-row limit.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn full_transcripts_wanted(
        &self,
        destinations: &[String],
        after: Option<&str>,
        limit: u64,
    ) -> Result<Vec<String>> {
        if destinations.is_empty() {
            return Ok(Vec::new());
        }
        let here = {
            use sea_orm::sea_query::ExprTrait as _;
            Expr::exists(
                Query::select()
                    .expr(Expr::val(1))
                    .from(edition_files::Entity)
                    .and_where(
                        Expr::col((edition_files::Entity, edition_files::Column::OwnerId))
                            .equals((requests::Entity, requests::Column::EditionId)),
                    )
                    .and_where(
                        Expr::col((edition_files::Entity, edition_files::Column::OwnerKind))
                            .eq("edition"),
                    )
                    .and_where(
                        Expr::col((edition_files::Entity, edition_files::Column::Destination))
                            .is_in(destinations.iter().cloned()),
                    )
                    .and_where(
                        Expr::col((edition_files::Entity, edition_files::Column::ProbedAt))
                            .is_not_null(),
                    )
                    .and_where(
                        Expr::col((edition_files::Entity, edition_files::Column::Role)).is_in([
                            FileRole::Audio.as_str(),
                            FileRole::Part.as_str(),
                            FileRole::Chapter.as_str(),
                        ]),
                    )
                    .to_owned(),
            )
        };
        let wanted = {
            use sea_orm::sea_query::ExprTrait as _;
            Expr::exists(has_transcript(
                (requests::Entity, requests::Column::EditionId),
                Some(Mode::Full),
            ))
            .not()
        };
        let mut query = requests::Entity::find()
            .filter(wanted)
            .filter(here)
            .order_by_asc(requests::Column::EditionId)
            .limit(limit.max(1).min(self.result_row_cap()));
        if let Some(after) = after {
            query = query.filter(requests::Column::EditionId.gt(after));
        }
        Ok(query
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|row| row.edition_id)
            .collect())
    }

    /// Records that someone asked a full transcript of `edition_id`. The
    /// request stands until the edition is removed.
    ///
    /// # Returns
    ///
    /// `false` for an unknown edition.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn request_full_transcript(&self, edition_id: &str) -> Result<bool> {
        self.execute_host_batch(batch::request(
            &format!("transcript-request-{}", uuid::Uuid::new_v4()),
            vec![batch::exec(
                "INSERT INTO edition_transcript_requests (edition_id, requested_at) \
                 SELECT ?, ? WHERE EXISTS (SELECT 1 FROM editions WHERE id = ?) \
                 AND NOT EXISTS (SELECT 1 FROM edition_transcript_requests WHERE edition_id = ?)",
                vec![
                    batch::text(edition_id),
                    batch::text(&now_str()),
                    batch::text(edition_id),
                    batch::text(edition_id),
                ],
            )],
        ))
        .await?;
        self.full_transcript_requested(edition_id).await
    }

    /// Whether someone asked a full transcript of `edition_id`.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn full_transcript_requested(&self, edition_id: &str) -> Result<bool> {
        Ok(requests::Entity::find_by_id(edition_id.to_owned())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .is_some())
    }

    /// Runs `req`, a batch that removes or publishes transcript rows of
    /// `edition_id`, under the edition's transcript lock.
    ///
    /// Such a batch touches the rows of every write of the edition, and
    /// two of them at once would each hold rows the other waits for.
    ///
    /// # Errors
    ///
    /// Returns an error when the batch fails.
    pub(super) async fn transcript_batch(
        &self,
        edition_id: &str,
        req: bookclerk_plugin_abi::ExecuteRequest,
    ) -> Result<bookclerk_plugin_abi::ExecuteReply> {
        self.execute_host_batch_with(
            req,
            crate::sql_plan::TxnConcurrency {
                locks: vec![crate::sql_plan::transcript_lock(edition_id)],
                skip_locked_statements: Vec::new(),
            },
            8,
        )
        .await
    }

    /// Forgets the transcript of `edition_id`, so the next walk makes one.
    ///
    /// For a job that began to write new transcript files over the old
    /// ones and could not finish: the old rows would name a mixture.
    ///
    /// # Errors
    ///
    /// Returns an error when the write fails.
    pub async fn forget_copy_transcript(&self, edition_id: &str) -> Result<()> {
        self.transcript_batch(
            edition_id,
            batch::request(
                &format!("transcript-forget-{}", uuid::Uuid::new_v4()),
                vec![batch::exec(
                    "DELETE FROM edition_file_transcripts WHERE edition_id = ?",
                    vec![batch::text(edition_id)],
                )],
            ),
        )
        .await?;
        Ok(())
    }

    /// Stores `transcript` as the transcript of its edition, replacing
    /// any earlier one.
    ///
    /// The earlier rows go first, then the new ones in batches, each only
    /// while its audio file row still belongs to the edition and carries
    /// the `written_at` the job read, then one statement makes them
    /// readable when every one landed and removes the rows of any other
    /// write of the edition, so two writers at once leave the transcript
    /// of the one that published last. A copy that changed meanwhile
    /// leaves no transcript rather than one that names files no longer
    /// there.
    ///
    /// # Returns
    ///
    /// `true` when the transcript is stored and readable.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when `transcript` is not well formed;
    /// otherwise the database error.
    pub async fn store_copy_transcript(&self, transcript: &NewCopyTranscript<'_>) -> Result<bool> {
        if !transcript.is_well_formed() {
            return Err(LibraryError::Invalid(
                "a transcript has a malformed model, revision, file list or length".to_string(),
            ));
        }
        let write = uuid::Uuid::new_v4().to_string();
        self.transcript_batch(
            transcript.edition_id,
            batch::request(
                &format!("transcript-{write}-clear"),
                vec![batch::exec(
                    "DELETE FROM edition_file_transcripts WHERE edition_id = ?",
                    vec![batch::text(transcript.edition_id)],
                )],
            ),
        )
        .await?;
        let status = if transcript.readable { "ok" } else { "unreadable" };
        let computed_at = now_str();
        let wanted = i64::try_from(transcript.files.len()).unwrap_or(i64::MAX);
        let int = |value: u64| batch::int(i64::try_from(value).unwrap_or(i64::MAX));
        for (round, files) in transcript.files.chunks(ROW_BATCH).enumerate() {
            let statements = files
                .iter()
                .map(|file| {
                    batch::exec(
                        "INSERT INTO edition_file_transcripts \
                         (destination, storage_key, edition_id, written_at, mode, status, model, \
                         revision, transcript_key, offset_ms, duration_ms, covered_ms, words, \
                         write_id, copy_files, complete, computed_at) \
                         SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ? \
                         WHERE EXISTS (SELECT 1 FROM edition_files WHERE destination = ? \
                         AND storage_key = ? AND written_at = ? AND owner_kind = 'edition' \
                         AND owner_id = ?)",
                        vec![
                            batch::text(&file.destination),
                            batch::text(&file.storage_key),
                            batch::text(transcript.edition_id),
                            batch::text(&file.written_at),
                            batch::text(transcript.mode.as_str()),
                            batch::text(status),
                            batch::text(transcript.model),
                            batch::text(transcript.revision),
                            batch::text(&file.transcript_key),
                            int(file.offset_ms),
                            int(file.duration_ms),
                            int(file.covered_ms),
                            int(file.words),
                            batch::text(&write),
                            batch::int(wanted),
                            batch::text(&computed_at),
                            batch::text(&file.destination),
                            batch::text(&file.storage_key),
                            batch::text(&file.written_at),
                            batch::text(transcript.edition_id),
                        ],
                    )
                })
                .collect();
            self.execute_host_batch(batch::request(
                &format!("transcript-{write}-{round}"),
                statements,
            ))
            .await?;
        }
        // Only this write knows its id, so the rows counted are its own.
        // The count is checked by the statement that publishes them, and
        // counts only the rows whose file still belongs to the edition
        // and carries the stamp the job read: a row that did not land,
        // one that left with its file, or a file taken over or written
        // again since its row landed, leaves none of them complete. The
        // same batch removes the rows of any other write of the edition,
        // so two nodes that describe two copies at once leave one
        // transcript, the one published last. Both hold the edition's
        // transcript lock meanwhile: each would otherwise hold its own
        // rows and wait for the other's.
        let reply = self
            .transcript_batch(transcript.edition_id, batch::request(
                &format!("transcript-{write}-complete"),
                vec![
                    batch::exec(
                    "UPDATE edition_file_transcripts SET complete = 1 WHERE write_id = ? \
                     AND (SELECT COUNT(*) FROM edition_file_transcripts t WHERE t.write_id = ? \
                     AND EXISTS (SELECT 1 FROM edition_files f WHERE f.destination = t.destination \
                     AND f.storage_key = t.storage_key AND f.written_at = t.written_at \
                     AND f.owner_kind = 'edition' AND f.owner_id = t.edition_id)) = ?",
                    vec![
                        batch::text(&write),
                        batch::text(&write),
                        batch::int(wanted),
                    ],
                ),
                batch::exec(
                    "DELETE FROM edition_file_transcripts WHERE edition_id = ? \
                     AND write_id <> ? AND EXISTS (SELECT 1 FROM edition_file_transcripts \
                     WHERE write_id = ? AND complete = 1)",
                    vec![
                        batch::text(transcript.edition_id),
                        batch::text(&write),
                        batch::text(&write),
                    ],
                )],
            ))
            .await?;
        if batch::rows_affected(&reply, 0) > 0 {
            return Ok(true);
        }
        self.execute_host_batch(batch::request(
            &format!("transcript-{write}-undo"),
            vec![batch::exec(
                "DELETE FROM edition_file_transcripts WHERE write_id = ?",
                vec![batch::text(&write)],
            )],
        ))
        .await?;
        Ok(false)
    }

    /// The stored transcript of `edition_id`: one entry for each audio
    /// file of the copy it was made of, in playing order. Empty when the
    /// edition has none.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn edition_transcript(&self, edition_id: &str) -> Result<Vec<FileTranscript>> {
        // A copy of many files is read in pages, and a transcript made
        // again between two pages would give rows of both, or only the
        // pages read before the old rows went. Such a read is made
        // again; one that keeps changing answers as "none yet".
        let mut rows = Vec::new();
        for _ in 0..GENERATION_READS {
            rows = crate::store::keyset::read_keyset(
                self,
                transcripts::Entity::find()
                    .filter(transcripts::Column::EditionId.eq(edition_id))
                    .filter(transcripts::Column::Complete.eq(1)),
                &[
                    transcripts::Column::Destination,
                    transcripts::Column::StorageKey,
                ],
            )
            .await?;
            if one_write(&rows) && self.still_whole(edition_id, &rows).await? {
                break;
            }
            rows.clear();
        }
        let mut files: Vec<FileTranscript> = rows.into_iter().filter_map(file_transcript).collect();
        files.sort_by(|a, b| {
            (a.offset_ms, &a.storage_key).cmp(&(b.offset_ms, &b.storage_key))
        });
        Ok(files)
    }

    /// Whether `rows`, read in pages, are still every complete row of
    /// their write: rows removed between two pages leave fewer than were
    /// read, and a write's rows never come back once removed.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    async fn still_whole(&self, edition_id: &str, rows: &[transcripts::Model]) -> Result<bool> {
        let Some(first) = rows.first() else {
            return Ok(true);
        };
        let standing = transcripts::Entity::find()
            .filter(transcripts::Column::EditionId.eq(edition_id))
            .filter(transcripts::Column::WriteId.eq(first.write_id.as_str()))
            .filter(transcripts::Column::Complete.eq(1))
            .count(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(u64::try_from(rows.len()).is_ok_and(|read| read == standing))
    }

    /// The audio files of `edition_id` on `destination` with the
    /// `written_at` each row carries now, in key order. A transcript row
    /// is stored only while its file still carries the stamp read here.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn edition_audio_stamps(
        &self,
        edition_id: &str,
        destination: &str,
    ) -> Result<Vec<(String, String)>> {
        let rows = crate::store::keyset::read_keyset(
            self,
            edition_files::Entity::find()
                .filter(edition_files::Column::OwnerKind.eq("edition"))
                .filter(edition_files::Column::OwnerId.eq(edition_id))
                .filter(edition_files::Column::Destination.eq(destination))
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
        Ok(rows
            .into_iter()
            .map(|row| (row.storage_key, row.written_at))
            .collect())
    }

    /// The authors of the work `edition_id` is an edition of, by name in
    /// the order they are credited: who an ebook made from the edition's
    /// transcript is by.
    ///
    /// # Returns
    ///
    /// At most 32 names; empty for an unknown edition and for a work with
    /// no author credited.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub async fn edition_authors(&self, edition_id: &str) -> Result<Vec<String>> {
        let Some(edition) = editions::Entity::find_by_id(edition_id.to_owned())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(Vec::new());
        };
        let Some(work_id) = expressions::Entity::find_by_id(edition.expression_id)
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .map(|expression| expression.work_id)
        else {
            return Ok(Vec::new());
        };
        let credited: Vec<String> = credits::Entity::find()
            .select_only()
            .column(credits::Column::ContributorId)
            .filter(credits::Column::TargetKind.eq("work"))
            .filter(credits::Column::TargetId.eq(work_id.as_str()))
            .filter(credits::Column::Role.eq("author"))
            .order_by_asc(credits::Column::Position)
            .order_by_asc(credits::Column::ContributorId)
            .limit(MAX_NAMES_OF_A_KIND)
            .into_column(credits::Column::ContributorId)
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        if credited.is_empty() {
            return Ok(Vec::new());
        }
        let rows = contributors::Entity::find()
            .filter(contributors::Column::Id.is_in(credited.iter().cloned()))
            .order_by_asc(contributors::Column::Id)
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(credited
            .iter()
            .filter_map(|id| {
                rows.iter()
                    .find(|row| &row.id == id)
                    .map(|row| row.name.clone())
            })
            .collect())
    }

    /// The names a reading of `edition_id` is likely to say: its title,
    /// its work's title, the series the work is in, and the people
    /// credited on the edition, its recording and its work. A speech
    /// model is given them as hints.
    ///
    /// # Returns
    ///
    /// The names in that order, at most 32 of each kind; empty for an
    /// unknown edition.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub async fn edition_spoken_names(&self, edition_id: &str) -> Result<Vec<String>> {
        let Some(edition) = editions::Entity::find_by_id(edition_id.to_owned())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(Vec::new());
        };
        let work_id = expressions::Entity::find_by_id(edition.expression_id.clone())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .map(|expression| expression.work_id);
        let mut names = vec![edition.title];
        if let Some(work_id) = &work_id {
            names.extend(
                works::Entity::find_by_id(work_id.clone())
                    .one(self.db())
                    .await
                    .map_err(LibraryError::Orm)?
                    .map(|work| work.title),
            );
            let entries: Vec<String> = series_entries::Entity::find()
                .select_only()
                .column(series_entries::Column::SeriesId)
                .filter(series_entries::Column::WorkId.eq(work_id.as_str()))
                .order_by_asc(series_entries::Column::SeriesId)
                .limit(MAX_NAMES_OF_A_KIND)
                .into_column(series_entries::Column::SeriesId)
                .all(self.db())
                .await
                .map_err(LibraryError::Orm)?;
            if !entries.is_empty() {
                names.extend(
                    series::Entity::find()
                        .filter(series::Column::Id.is_in(entries))
                        .order_by_asc(series::Column::Id)
                        .all(self.db())
                        .await
                        .map_err(LibraryError::Orm)?
                        .into_iter()
                        .map(|row| row.name),
                );
            }
        }
        let targets = [
            Some(("edition", edition.id.as_str())),
            Some(("expression", edition.expression_id.as_str())),
            work_id.as_deref().map(|id| ("work", id)),
        ];
        let mut people: Vec<String> = Vec::new();
        for (kind, id) in targets.into_iter().flatten() {
            let credited: Vec<String> = credits::Entity::find()
                .select_only()
                .column(credits::Column::ContributorId)
                .filter(credits::Column::TargetKind.eq(kind))
                .filter(credits::Column::TargetId.eq(id))
                .order_by_asc(credits::Column::Position)
                .order_by_asc(credits::Column::ContributorId)
                .order_by_asc(credits::Column::Role)
                .limit(MAX_NAMES_OF_A_KIND)
                .into_column(credits::Column::ContributorId)
                .all(self.db())
                .await
                .map_err(LibraryError::Orm)?;
            people.extend(credited.into_iter().filter(|id| !people.contains(id)).collect::<Vec<_>>());
        }
        if !people.is_empty() {
            let rows = contributors::Entity::find()
                .filter(contributors::Column::Id.is_in(people.iter().cloned()))
                .order_by_asc(contributors::Column::Id)
                .all(self.db())
                .await
                .map_err(LibraryError::Orm)?;
            // In credit order, as the people were found.
            names.extend(people.iter().filter_map(|id| {
                rows.iter()
                    .find(|row| &row.id == id)
                    .map(|row| row.name.clone())
            }));
        }
        Ok(names)
    }
}
