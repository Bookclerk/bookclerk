//! The words of stored transcripts, for the search index
//! (`docs/adr/transcripts.md`, *Words*).
//!
//! A transcript's text is a file only the node that holds the audio can
//! read, and every node keeps a search index of its own. The `transcribe`
//! job therefore counts a transcript's words into this table, stamped with
//! the transcript's write id, and tells every index to read the book again
//! with an `edition_updated` event. Words whose transcript is gone are not
//! read, and [`LibraryStore::prune_orphan_transcript_words`] removes them.

use std::collections::{BTreeMap, HashMap, HashSet};

use bookclerk_transcript::words::SpokenWords;
use sea_orm::sea_query::Query;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::chapters::edition_field_event;
use super::library_model::{find_chunked_columns, find_chunked_paged};
use super::transcripts::standing_writes;
use super::{now_str, LibraryStore};
use crate::column_read::SelectColumnExt;
use crate::entities::edition_transcript_words as words;
use crate::error::{LibraryError, Result};
use crate::store_support::batch;

/// Most segments one transcript's words may take.
pub const MAX_WORD_SEGMENTS: usize = 1_024;

/// Most segments one write batch carries: about 100 KB of them, which the
/// smallest request a database plugin accepts holds once encoded.
const SEGMENT_BATCH: usize = 4;

/// Most editions one pass of a prune looks up at a time.
const PRUNE_PAGE: u64 = 200;

/// Name of the change in an `edition_updated` event's `fields`.
const EVENT_FIELD: &str = "transcript";

impl LibraryStore {
    /// One page of the editions whose transcript on `destinations` holds
    /// text and has no words stored, in id order after `after`.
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
    pub async fn transcripts_without_words(
        &self,
        destinations: &[String],
        after: Option<&str>,
        limit: u64,
    ) -> Result<Vec<String>> {
        let counted = Query::select()
            .column(words::Column::WriteId)
            .from(words::Entity)
            .and_where(words::Column::Seq.eq(0))
            .to_owned();
        self.transcripts_outside(destinations, counted, after, limit)
            .await
    }

    /// Stores `spoken` as the words of the transcript `write_id` of
    /// `edition_id`, removes the words of any other transcript of it and
    /// publishes an `edition_updated` event, so every node's search index
    /// reads them.
    ///
    /// Each write lands only while the transcript stands. The first segment
    /// goes last: with it the words are whole.
    ///
    /// # Arguments
    ///
    /// * `edition_id` - The edition that was listened to.
    /// * `write_id` - The transcript's write id
    ///   ([`super::transcripts::FileTranscript::write_id`]).
    /// * `spoken` - Its words. None at all is stored too, so the
    ///   transcript is not read again for them.
    ///
    /// # Returns
    ///
    /// `true` when the words are stored; `false` when the transcript was
    /// made again or left meanwhile.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for more than [`MAX_WORD_SEGMENTS`]
    /// segments; otherwise the database error.
    pub async fn store_transcript_words(
        &self,
        edition_id: &str,
        write_id: &str,
        spoken: &SpokenWords,
    ) -> Result<bool> {
        let segments = spoken.to_segments();
        if segments.len() > MAX_WORD_SEGMENTS {
            return Err(LibraryError::Invalid(
                "a transcript has too many words to store".to_string(),
            ));
        }
        let standing = "EXISTS (SELECT 1 FROM edition_file_transcripts \
                        WHERE edition_id = ? AND write_id = ? AND complete = 1)";
        let binds = [batch::text(edition_id), batch::text(write_id)];
        let write = uuid::Uuid::new_v4();
        let mut rows = Vec::with_capacity(segments.len());
        for (seq, segment) in (0_i64..).zip(&segments) {
            let mut values = vec![
                batch::text(edition_id),
                batch::text(write_id),
                batch::int(seq),
                batch::blob(segment),
            ];
            values.extend(binds.iter().cloned());
            // Another node may be storing the same words of the same
            // transcript; whose row lands does not matter.
            rows.push(batch::exec(
                &format!(
                    "INSERT OR IGNORE INTO edition_transcript_words \
                     (edition_id, write_id, seq, data) SELECT ?, ?, ?, ? WHERE {standing}"
                ),
                values,
            ));
        }
        rows.reverse();
        let first = rows.pop();
        for (round, statements) in rows.chunks(SEGMENT_BATCH).enumerate() {
            self.transcript_batch(
                edition_id,
                batch::request(
                    &format!("transcript-words-{write}-{round}"),
                    statements.to_vec(),
                ),
            )
            .await?;
        }
        let mut statements: Vec<_> = first.into_iter().collect();
        let mut others = vec![batch::text(edition_id), batch::text(write_id)];
        others.extend(binds.iter().cloned());
        statements.push(batch::exec(
            &format!(
                "DELETE FROM edition_transcript_words \
                 WHERE edition_id = ? AND write_id <> ? AND {standing}"
            ),
            others,
        ));
        statements.push(edition_field_event(
            edition_id,
            EVENT_FIELD,
            &format!("{EVENT_FIELD}:{write_id}"),
            &now_str(),
            standing,
            &binds,
        ));
        let event = statements.len() - 1;
        let reply = self
            .transcript_batch(
                edition_id,
                batch::request(&format!("transcript-words-{write}-whole"), statements),
            )
            .await?;
        Ok(batch::rows_affected(&reply, event) > 0)
    }

    /// The words of the standing transcripts of `edition_ids`, by edition.
    /// An edition with no transcript, or whose words are not stored yet or
    /// cannot be read, is absent. So is one whose transcript is made again or
    /// leaves while its words are read; the event of that change has the
    /// index read the edition again.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn transcript_words(
        &self,
        edition_ids: &[String],
    ) -> Result<HashMap<String, SpokenWords>> {
        let segments = self.word_segments(edition_ids).await?;
        self.whole_words(edition_ids, segments).await
    }

    /// The stored segments of the standing transcripts of `edition_ids`, in
    /// order within each transcript. Read in pages: a transcript that
    /// leaves meanwhile may be cut short.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    #[doc(hidden)]
    pub async fn word_segments(&self, edition_ids: &[String]) -> Result<Vec<words::Model>> {
        find_chunked_paged::<words::Entity, _>(
            self,
            edition_ids,
            &[
                words::Column::EditionId,
                words::Column::WriteId,
                words::Column::Seq,
            ],
            |part| {
                words::Entity::find()
                    .filter(words::Column::EditionId.is_in(part.iter().cloned()))
                    .filter(words::Column::WriteId.in_subquery(standing_writes()))
            },
        )
        .await
    }

    /// The words `rows` hold ([`Self::word_segments`] of `edition_ids`),
    /// for each transcript that still stands. Its first segment is stored
    /// last and all of them go at once, so one that stands after the read
    /// was read whole.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    #[doc(hidden)]
    pub async fn whole_words(
        &self,
        edition_ids: &[String],
        rows: Vec<words::Model>,
    ) -> Result<HashMap<String, SpokenWords>> {
        /// One transcript whose words are stored, decoded by column name.
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct Standing {
            /// `edition_transcript_words.write_id`.
            write_id: String,
        }
        if rows.is_empty() {
            return Ok(HashMap::new());
        }
        let standing: HashSet<String> = find_chunked_columns::<words::Entity, Standing, _>(
            self,
            edition_ids,
            words::Column::WriteId,
            |row| &row.write_id,
            |part| {
                words::Entity::find()
                    .select_only()
                    .column(words::Column::WriteId)
                    .filter(words::Column::EditionId.is_in(part.iter().cloned()))
                    .filter(words::Column::Seq.eq(0))
                    .filter(words::Column::WriteId.in_subquery(standing_writes()))
            },
        )
        .await?
        .into_iter()
        .map(|row| row.write_id)
        .collect();
        let mut writes: BTreeMap<_, Vec<words::Model>> = BTreeMap::new();
        for row in rows {
            writes
                .entry((row.edition_id.clone(), row.write_id.clone()))
                .or_default()
                .push(row);
        }
        let mut found = HashMap::with_capacity(writes.len());
        for ((edition_id, write_id), segments) in writes {
            // Not whole until its first segment is there.
            if segments.first().is_none_or(|row| row.seq != 0) || !standing.contains(&write_id) {
                continue;
            }
            let mut spoken = SpokenWords::default();
            let read = segments
                .iter()
                .try_for_each(|row| spoken.read_segment(&row.data));
            match read {
                Ok(()) => {
                    found.insert(edition_id, spoken);
                }
                Err(error) => {
                    tracing::warn!(edition_id, %error, "the words of a transcript cannot be read");
                }
            }
        }
        Ok(found)
    }

    /// Deletes the words whose transcript no longer stands (it was made
    /// again, forgotten, or left with its audio) and publishes an
    /// `edition_updated` event for each edition that lost some, so every
    /// node's search index drops them.
    ///
    /// # Returns
    ///
    /// How many editions lost words.
    ///
    /// # Errors
    ///
    /// Returns the database error of a failed read or write.
    pub async fn prune_orphan_transcript_words(&self) -> Result<u64> {
        let orphaned = "write_id NOT IN \
                        (SELECT write_id FROM edition_file_transcripts WHERE complete = 1)";
        let mut pruned = 0_u64;
        let mut after = String::new();
        loop {
            let page = words::Entity::find()
                .select_only()
                .column(words::Column::EditionId)
                .distinct()
                .filter(words::Column::EditionId.gt(after.as_str()))
                .filter(words::Column::WriteId.not_in_subquery(standing_writes()))
                .order_by_asc(words::Column::EditionId)
                .limit(PRUNE_PAGE.min(self.result_row_cap()))
                .into_column(words::Column::EditionId)
                .all(self.db())
                .await
                .map_err(LibraryError::Orm)?;
            let Some(last) = page.last() else {
                return Ok(pruned);
            };
            after.clone_from(last);
            for edition_id in &page {
                let write = uuid::Uuid::new_v4();
                let lost = format!(
                    "EXISTS (SELECT 1 FROM edition_transcript_words \
                     WHERE edition_id = ? AND {orphaned})"
                );
                let reply = self
                    .transcript_batch(
                        edition_id,
                        batch::request(
                            &format!("transcript-words-prune-{write}"),
                            vec![
                                edition_field_event(
                                    edition_id,
                                    EVENT_FIELD,
                                    &format!("{EVENT_FIELD}:gone"),
                                    &now_str(),
                                    &lost,
                                    &[batch::text(edition_id)],
                                ),
                                batch::exec(
                                    &format!(
                                        "DELETE FROM edition_transcript_words \
                                         WHERE edition_id = ? AND {orphaned}"
                                    ),
                                    vec![batch::text(edition_id)],
                                ),
                            ],
                        ),
                    )
                    .await?;
                if batch::rows_affected(&reply, 1) > 0 {
                    pruned += 1;
                }
            }
        }
    }
}
