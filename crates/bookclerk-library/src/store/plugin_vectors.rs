//! What is said in the stored recordings, as plugins read it through
//! `env.LIBRARY` (`docs/adr/plugin-library-bindings.md`,
//! `docs/adr/transcripts.md`).
//!
//! A recording is one vector made of its transcript, never the text. It is
//! named by the fingerprints of the audio files the transcript was made of,
//! so one is listed only while every one of them has a print of the bytes
//! that were listened to. The answer names no destination, file or holder.

use std::collections::{BTreeSet, HashMap};

use bookclerk_plugin_abi::library::CheckedPage;
use bookclerk_plugin_abi::{PluginError, RecordingVector, VectorPage, MAX_FINGERPRINT_FILES};
use bookclerk_transcript::passages::VECTOR_FORMAT;
use bookclerk_transcript::plan::Mode;
use sea_orm::sea_query::{Query, SelectStatement};
use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _, QuerySelect as _};

use super::library_model::{find_chunked_columns, find_chunked_paged};
use super::patron_activity::refusal;
use super::patron_activity_lists::{PageOrder, Position};
use super::plugin_fingerprints::FileKey;
use super::vectors::VECTOR_KIND_TRANSCRIPT;
use super::LibraryStore;
use crate::entities::{edition_file_transcripts as transcripts, edition_files, embeddings};
use crate::error::Result;

/// A transcript as its vector is listed: which recording it is of, and how
/// much of that was listened to.
struct Heard {
    /// The store the copy came from, when all its files name the same one.
    store: Option<String>,
    /// The digest of each file's print, in playing order.
    files: Vec<String>,
    /// Whether only samples were listened to.
    sampled: bool,
    /// How much was listened to, in milliseconds.
    covered_ms: u64,
}

/// The write ids of the transcripts that stand.
fn standing_writes() -> SelectStatement {
    Query::select()
        .column(transcripts::Column::WriteId)
        .from(transcripts::Entity)
        .and_where(transcripts::Column::Complete.eq(1))
        .and_where(transcripts::Column::Status.eq("ok"))
        .to_owned()
}

impl LibraryStore {
    /// One page of the vectors of what is said in the stored recordings, by
    /// edition id.
    ///
    /// The caller has checked that the operator approved reading them. A
    /// page ends early once it names [`MAX_FINGERPRINT_FILES`] files, and a
    /// recording without a print of every file is passed over.
    ///
    /// # Arguments
    ///
    /// * `page` - The checked cursor and limit.
    ///
    /// # Errors
    ///
    /// `invalid_cursor` for a cursor this did not answer, and `unavailable`
    /// when the library cannot be read.
    pub async fn plugin_vectors(
        &self,
        page: CheckedPage<'_>,
    ) -> std::result::Result<VectorPage, PluginError> {
        let from = Position::parse(page.cursor, 3)?;
        self.vectors_from(&from, page.limit).await.map_err(refusal)
    }

    /// [`Self::plugin_vectors`] from a position: the edition, model and
    /// revision of the last vector the page before read.
    async fn vectors_from(&self, from: &Position, limit: u32) -> Result<VectorPage> {
        use embeddings::Column as C;
        let select = embeddings::Entity::find()
            .filter(C::TargetKind.eq(VECTOR_KIND_TRANSCRIPT))
            .filter(C::TextHash.in_subquery(standing_writes()));
        let key_of = |row: &embeddings::Model| {
            [
                row.target_id.clone(),
                row.model.clone(),
                row.revision.clone(),
            ]
        };
        let (rows, mut cursor) = self
            .patron_activity_rows(
                select,
                PageOrder {
                    keys: [C::TargetId, C::Model, C::Revision],
                    ties: Vec::new(),
                },
                from,
                limit,
                key_of,
            )
            .await?;
        let named: BTreeSet<String> = rows.iter().map(|row| row.target_id.clone()).collect();
        let edition_ids: Vec<String> = named.into_iter().collect();
        let heard = self.recordings_heard(&edition_ids).await?;
        let most = usize::try_from(MAX_FINGERPRINT_FILES).unwrap_or(usize::MAX);
        let mut files = 0_usize;
        let mut vectors: Vec<RecordingVector> = Vec::new();
        let mut last: Option<[String; 3]> = None;
        for row in rows {
            let key = key_of(&row);
            // A transcript made again since has no vector of its own yet.
            if let Some(heard) = heard.get(&row.text_hash) {
                files = files.saturating_add(heard.files.len());
                if files > most && !vectors.is_empty() {
                    cursor = last.map(|last| Position::at(last.to_vec(), 1).encode());
                    break;
                }
                vectors.push(RecordingVector {
                    edition_id: row.target_id,
                    store: heard.store.clone(),
                    files: heard.files.clone(),
                    model: row.model,
                    revision: row.revision,
                    format: VECTOR_FORMAT,
                    sampled: heard.sampled,
                    covered_ms: heard.covered_ms,
                    vector: row.vector,
                });
            }
            last = Some(key);
        }
        Ok(VectorPage { vectors, cursor })
    }

    /// How many files each complete transcript of `edition_ids` is of, by
    /// write id.
    async fn files_heard(&self, edition_ids: &[String]) -> Result<HashMap<String, i64>> {
        use transcripts::Column as C;
        /// One write's rows, counted; decoded by column name.
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct Write {
            /// `edition_file_transcripts.write_id`.
            write_id: String,
            /// Its complete rows.
            files: i64,
        }
        let counted = find_chunked_columns::<transcripts::Entity, Write, _>(
            self,
            edition_ids,
            C::WriteId,
            |write| &write.write_id,
            |part| {
                transcripts::Entity::find()
                    .select_only()
                    .column(C::WriteId)
                    .column_as(C::StorageKey.count(), "files")
                    .filter(C::Complete.eq(1))
                    .filter(C::EditionId.is_in(part.iter().cloned()))
                    .group_by(C::WriteId)
            },
        )
        .await?;
        Ok(counted
            .into_iter()
            .map(|write| (write.write_id, write.files))
            .collect())
    }

    /// The transcripts of `edition_ids` whose every file has a print of the
    /// bytes that were listened to, by write id.
    async fn recordings_heard(&self, edition_ids: &[String]) -> Result<HashMap<String, Heard>> {
        use transcripts::Column as C;
        let rows = find_chunked_paged::<transcripts::Entity, _>(
            self,
            edition_ids,
            &[C::Destination, C::StorageKey],
            |part| {
                transcripts::Entity::find()
                    .filter(C::Complete.eq(1))
                    .filter(C::Status.eq("ok"))
                    .filter(C::EditionId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        // Read after the rows, so it tells when some went between two pages.
        let standing = self.files_heard(edition_ids).await?;
        let stored: HashMap<FileKey, edition_files::Model> = self
            .audio_files_of(edition_ids)
            .await?
            .into_iter()
            .map(|row| ((row.destination.clone(), row.storage_key.clone()), row))
            .collect();
        let prints = self.current_prints_of(edition_ids).await?;
        let mut writes: HashMap<String, Vec<transcripts::Model>> = HashMap::new();
        for row in rows {
            writes.entry(row.write_id.clone()).or_default().push(row);
        }
        let most = usize::try_from(MAX_FINGERPRINT_FILES).unwrap_or(usize::MAX);
        let mut heard = HashMap::new();
        for (write, mut rows) in writes {
            // A transcript made again while its rows were read leaves the
            // first of them, which would name another recording.
            let whole = i64::try_from(rows.len()).ok() == standing.get(&write).copied();
            if rows.len() > most || !whole {
                continue;
            }
            rows.sort_by(|a, b| (a.offset_ms, &a.storage_key).cmp(&(b.offset_ms, &b.storage_key)));
            let mut files = Vec::with_capacity(rows.len());
            let mut stores: BTreeSet<Option<String>> = BTreeSet::new();
            for row in &rows {
                let key = (row.destination.clone(), row.storage_key.clone());
                // The print and the text must be of the same bytes. The file
                // is asked too, for the store these bytes came from.
                let file = stored
                    .get(&key)
                    .filter(|file| file.written_at == row.written_at);
                let print = prints
                    .get(&key)
                    .filter(|(written_at, _)| *written_at == row.written_at)
                    .map(|(_, print)| print);
                let (Some(file), Some(print)) = (file, print) else {
                    break;
                };
                files.push(print.digest.clone());
                // A file of no library copy may be an upload.
                stores.insert(
                    file.source_store
                        .clone()
                        .filter(|_| file.copy_format.is_some()),
                );
            }
            if files.len() < rows.len() {
                continue;
            }
            let store = if stores.len() == 1 {
                stores.pop_first().flatten()
            } else {
                None
            };
            heard.insert(
                write,
                Heard {
                    store,
                    files,
                    sampled: rows
                        .iter()
                        .any(|row| Mode::parse(&row.mode) != Some(Mode::Full)),
                    covered_ms: rows
                        .iter()
                        .filter_map(|row| u64::try_from(row.covered_ms).ok())
                        .fold(0, u64::saturating_add),
                },
            );
        }
        Ok(heard)
    }
}
