//! What Discover reads of each held work for a taste, kept current work
//! by work (`taste_work_rows`).
//!
//! A taste is built from every work the library holds. Reading each
//! work's model for every build costs the library's size each time; these
//! rows hold the result of that read ([`TasteTitle`]) per work, so a build
//! reads one narrow table and a new book costs one book's work.
//!
//! - **Kept by the page index refresh.**
//!   [`LibraryStore::refresh_library_works`] refreshes the rows of the
//!   works it is given, so the library events that keep the page index
//!   current (holdings added and removed, editions linked, updated and
//!   acquired) keep these rows current, and the index rebuild fills them
//!   for a library that has none.
//! - **A checksum decides what changed.** A row carries the SHA-256 of its
//!   title. A refresh that derives the same title again leaves the row's
//!   title alone and moves no counter; one that adds, removes or changes a
//!   held title moves the `*held` counter
//!   ([`TasteInputKey::Held`]) in the batch that writes the row. A taste's
//!   input fence reads that counter, so a taste is stale only when
//!   something it reads of the held works changed.
//! - **The full read stays as the fallback.** While the rows have no
//!   finished build of [`TASTE_ROWS_LAYOUT`] (a new library, a database
//!   copied to another backend, a new layout), and whenever a row does not
//!   match its checksum or does not parse, the titles are read from the
//!   library's model as before; the rows found wrong are refreshed.
//!
//! Two refreshes of one work can race on different nodes. Each stamps the
//! row with the time it started reading, and a write only replaces a row
//! stamped no later, as the page index's rows do. A title wider than one
//! piece the database plugin carries continues in `taste_work_row_parts`,
//! each piece written only while the row still carries the writing
//! refresh's stamp.

use std::collections::{BTreeMap, BTreeSet};

use chrono::Utc;
use sea_orm::sea_query::Expr;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::library_model::{find_chunked, find_chunked_paged};
use super::taste_inputs::{taste_input_bump, TasteInputKey};
use super::write_batches::WriteBatches;
use super::LibraryStore;
use crate::control_plane::batch;
use crate::entities::{
    editions, expressions, store_listings, taste_work_row_parts, taste_work_rows,
};
use crate::error::Result;
use crate::models::TasteTitle;

/// Layout of `taste_work_rows` this binary writes. A library whose rows
/// have no finished build of this layout reads its titles from the model
/// and is rebuilt; bump it when [`TasteTitle`] gains, loses or renames a
/// field, or a field is derived another way.
pub const TASTE_ROWS_LAYOUT: i64 = 1;

/// The `discover_input_revisions` key under which the layout of the last
/// finished build of the rows is kept (0 when there was none).
pub(crate) const TASTE_ROWS_LAYOUT_KEY: &str = "*held-layout";

/// Most rows read per keyset page of the rows; narrowed to the database
/// plugin's `maxResultRows`, and halved when a reply is refused as over a
/// negotiated limit.
const ROWS_PAGE: u64 = 1_000;

/// Bytes left free in a statement that writes one piece, for the row's
/// other binds (ids, digest, stamps).
const PIECE_HEADROOM: usize = 512;

/// Fewest bytes a piece is cut to, whatever the database plugin allows.
const PIECE_FLOOR: usize = 64;

/// Holds while the work's row carries the stamp bound after the work id.
const STAMP_FENCE: &str =
    "EXISTS (SELECT 1 FROM taste_work_rows WHERE work_id = ? AND refreshed_at = ?)";

/// The stored JSON of `title` and its checksum.
///
/// # Errors
///
/// Returns the serialization error.
fn encode(title: &TasteTitle) -> Result<(String, String)> {
    let body = serde_json::to_string(title).map_err(|err| {
        crate::error::LibraryError::Other(anyhow::anyhow!("taste title did not serialize: {err}"))
    })?;
    let digest = checksum(&body);
    Ok((body, digest))
}

/// Lowercase hex SHA-256 of `body`.
fn checksum(body: &str) -> String {
    hex::encode(Sha256::digest(body.as_bytes()))
}

/// What a refresh found already stored for a work: its row without the
/// body.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredHead {
    /// Whether the row is a held work's.
    held: bool,
    /// The stored title's checksum.
    digest: String,
    /// How many pieces the stored title is cut into.
    parts: i64,
}

/// What a write of taste rows does with a work whose title reads as its
/// stored checksum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowWrite {
    /// Stamp the row, so an older refresh still loses to this one.
    Refresh,
    /// Write the title whole: the stored body is not what the checksum
    /// names.
    Rewrite,
    /// Leave the row alone, stamp included.
    Confirm,
}

/// The rows as one read found them.
#[derive(Debug, Default)]
pub(crate) struct ReadRows {
    /// The titles of the rows that matched their checksum, in work id
    /// order.
    pub titles: Vec<TasteTitle>,
    /// The works whose row did not match its checksum, lacked a piece or
    /// did not parse.
    pub wrong: Vec<String>,
}

impl LibraryStore {
    /// Bytes per piece of a stored title on this store's database plugin.
    fn taste_row_piece_bytes(&self) -> usize {
        crate::control_plane::chunk_bytes(self.db_capabilities())
            .saturating_sub(PIECE_HEADROOM)
            .max(PIECE_FLOOR)
    }

    /// Refreshes the taste rows of `work_ids`: stores each held work's
    /// title and keeps an empty row for a work nobody holds (the row of a
    /// work that is gone went with the work).
    ///
    /// The `*held` counter moves, in the batch that writes the row, for
    /// each work whose held title was added, removed or changed; a work
    /// whose title reads the same as its stored checksum moves nothing.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - The works to refresh, episodes by their own id.
    ///
    /// # Returns
    ///
    /// How many works' held titles were added, removed or changed.
    ///
    /// # Errors
    ///
    /// Returns [`crate::LibraryError::Orm`] or a batch error when a read
    /// or write fails.
    pub async fn refresh_taste_work_rows(&self, work_ids: &[String]) -> Result<u64> {
        self.write_taste_work_rows(work_ids, RowWrite::Refresh)
            .await
    }

    /// [`Self::refresh_taste_work_rows`] for rows a read found wrong: each
    /// held title is written whole even when its checksum is the stored
    /// one, since the stored body is not what the checksum names.
    ///
    /// # Errors
    ///
    /// As [`Self::refresh_taste_work_rows`].
    pub(crate) async fn rewrite_taste_work_rows(&self, work_ids: &[String]) -> Result<u64> {
        self.write_taste_work_rows(work_ids, RowWrite::Rewrite)
            .await
    }

    /// Brings the taste rows of the works `listing_ids` sell up to date
    /// after a write to those listings, or to the editions they sell, that
    /// no library event announces: a rescan that only corrects a listing's
    /// categories, an identifier or other field a plan attaches without an
    /// event, or the store text (subtitle, series id, cover) filled after
    /// the listing was resolved.
    ///
    /// Each work is followed under its own id, an episode's too, and only
    /// when its row says somebody holds it, whichever of its listings was
    /// written: a catalog answer nobody holds costs four reads and gains
    /// no row, and a held work that has no row yet gets one from the
    /// refresh its own event asks for. A work whose title still reads as
    /// its stored checksum is left alone, stamp included: its row was
    /// written by a refresh that already saw the rows as they are now.
    ///
    /// # Arguments
    ///
    /// * `listing_ids` - The listings that were written.
    ///
    /// # Returns
    ///
    /// How many works' held titles were changed or removed.
    ///
    /// # Errors
    ///
    /// As [`Self::refresh_taste_work_rows`].
    pub(crate) async fn refresh_taste_rows_of_listings(
        &self,
        listing_ids: &[String],
    ) -> Result<u64> {
        /// The distinct values of `values`, in order.
        fn distinct(values: impl Iterator<Item = String>) -> Vec<String> {
            values.collect::<BTreeSet<_>>().into_iter().collect()
        }
        let ids = distinct(listing_ids.iter().cloned());
        if ids.is_empty() {
            return Ok(0);
        }
        let edition_ids = distinct(
            find_chunked(self, &ids, |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| row.edition_id),
        );
        let expression_ids = distinct(
            find_chunked(self, &edition_ids, |part| {
                editions::Entity::find().filter(editions::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| row.expression_id),
        );
        let work_ids = distinct(
            find_chunked(self, &expression_ids, |part| {
                expressions::Entity::find()
                    .filter(expressions::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| row.work_id),
        );
        let held: Vec<String> = self
            .stored_taste_heads(&work_ids)
            .await?
            .into_iter()
            .filter(|(_, head)| head.held)
            .map(|(work_id, _)| work_id)
            .collect();
        self.write_taste_work_rows(&held, RowWrite::Confirm).await
    }

    /// Refreshes the rows of `work_ids` as `mode` says.
    async fn write_taste_work_rows(&self, work_ids: &[String], mode: RowWrite) -> Result<u64> {
        let ids: Vec<String> = work_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Ok(0);
        }
        // Stamped before anything is read, so a refresh that read the
        // works later always wins.
        let refreshed_at = super::library_index::stamp(Utc::now());
        let stored = self.stored_taste_heads(&ids).await?;
        let mut titles: BTreeMap<String, TasteTitle> = self
            .taste_titles_of(&ids)
            .await?
            .into_iter()
            .map(|title| (title.work_id.clone(), title))
            .collect();
        let width = self.taste_row_piece_bytes();
        let mut plan = WriteBatches::new(self.db_capabilities(), "taste row");
        let mut batches = Vec::new();
        let mut changed = 0_u64;
        for work_id in &ids {
            let write = titles.remove(work_id).as_ref().map(encode).transpose()?;
            let before = stored.get(work_id);
            let moves = match (&write, before) {
                (Some((_, digest)), Some(head)) => !head.held || head.digest != *digest,
                (Some(_), None) => true,
                (None, Some(head)) => head.held,
                (None, None) => false,
            };
            if mode == RowWrite::Confirm && !moves {
                continue;
            }
            changed += u64::from(moves);
            // The row's statements, which share a batch, and the later
            // pieces' after them.
            let mut group = Vec::new();
            let mut pieces = Vec::new();
            match &write {
                None => {
                    // Nobody holds the work (or it is gone, and its row
                    // went with it: the insert then adds none).
                    group.push(empty_row(work_id));
                    group.push(batch::exec(
                        "UPDATE taste_work_rows SET held = 0, digest = '', parts = 0, \
                            refreshed_at = ?, body = '' \
                         WHERE work_id = ? AND refreshed_at <= ?",
                        vec![
                            batch::text(&refreshed_at),
                            batch::text(work_id),
                            batch::text(&refreshed_at),
                        ],
                    ));
                    if before.is_some_and(|head| head.parts > 1) {
                        pieces.push(drop_pieces(work_id, &refreshed_at));
                    }
                }
                Some((body, digest)) => {
                    let cut = crate::control_plane::cut_text(body, width);
                    let same = mode != RowWrite::Rewrite
                        && before.is_some_and(|head| {
                            head.held && head.digest == *digest && head.parts == 1 && cut.len() == 1
                        });
                    if same {
                        // The same title in one piece: only the stamp
                        // moves, so an older refresh still loses to this
                        // one.
                        group.push(batch::exec(
                            "UPDATE taste_work_rows SET refreshed_at = ? \
                             WHERE work_id = ? AND refreshed_at <= ? AND held = 1 AND digest = ?",
                            vec![
                                batch::text(&refreshed_at),
                                batch::text(work_id),
                                batch::text(&refreshed_at),
                                batch::text(digest),
                            ],
                        ));
                    } else {
                        let parts = i64::try_from(cut.len()).unwrap_or(i64::MAX);
                        group.push(empty_row(work_id));
                        group.push(batch::exec(
                            "UPDATE taste_work_rows SET held = 1, digest = ?, parts = ?, \
                                refreshed_at = ?, body = ? \
                             WHERE work_id = ? AND refreshed_at <= ?",
                            vec![
                                batch::text(digest),
                                batch::int(parts),
                                batch::text(&refreshed_at),
                                batch::text(cut.first().copied().unwrap_or_default()),
                                batch::text(work_id),
                                batch::text(&refreshed_at),
                            ],
                        ));
                        if cut.len() > 1 || before.is_some_and(|head| head.parts > 1) {
                            pieces.push(drop_pieces(work_id, &refreshed_at));
                        }
                        for (seq, piece) in (1_i64..).zip(cut.iter().skip(1)) {
                            pieces.push(batch::exec(
                                &format!(
                                    "INSERT OR IGNORE INTO taste_work_row_parts \
                                        (work_id, seq, body) SELECT ?, ?, ? WHERE {STAMP_FENCE}"
                                ),
                                vec![
                                    batch::text(work_id),
                                    batch::int(seq),
                                    batch::text(piece),
                                    batch::text(work_id),
                                    batch::text(&refreshed_at),
                                ],
                            ));
                        }
                    }
                }
            }
            if moves {
                // After the row's write, so the counter row is locked
                // last, and in its batch, so no reader sees one without
                // the other.
                group.extend(taste_input_bump(TasteInputKey::Held));
            }
            batches.extend(plan.push_group(group)?);
            for piece in pieces {
                // Batches run in order, so a piece lands after its row.
                batches.extend(plan.push(piece)?);
            }
        }
        batches.extend(plan.finish());
        for statements in batches {
            let operation_id = format!("taste-rows-{}", Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        Ok(changed)
    }

    /// The stored rows of `work_ids` without their bodies, by work id.
    async fn stored_taste_heads(
        &self,
        work_ids: &[String],
    ) -> Result<BTreeMap<String, StoredHead>> {
        Ok(find_chunked(self, work_ids, |part| {
            // The body is not read: a refresh compares checksums.
            taste_work_rows::Entity::find()
                .select_only()
                .column(taste_work_rows::Column::WorkId)
                .column(taste_work_rows::Column::Held)
                .column(taste_work_rows::Column::Digest)
                .column(taste_work_rows::Column::Parts)
                .column(taste_work_rows::Column::RefreshedAt)
                .column_as(Expr::cust("''"), "body")
                .filter(taste_work_rows::Column::WorkId.is_in(part.iter().cloned()))
        })
        .await?
        .into_iter()
        .map(|row| {
            (
                row.work_id,
                StoredHead {
                    held: row.held != 0,
                    digest: row.digest,
                    parts: row.parts,
                },
            )
        })
        .collect())
    }

    /// Whether the taste rows have a finished build of
    /// [`TASTE_ROWS_LAYOUT`], so [`Self::taste_titles`] reads them.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn taste_rows_built(&self) -> Result<bool> {
        Ok(self.taste_input_fence_of("").await?.held_rows_built())
    }

    /// The statements that record a finished build of
    /// [`TASTE_ROWS_LAYOUT`], for the batch that records the page index's.
    pub(crate) fn taste_rows_built_statements() -> [bookclerk_plugin_abi::TypedDbStatement; 2] {
        [
            batch::exec(
                "INSERT OR IGNORE INTO discover_input_revisions (fence_key, revision) \
                 VALUES (?, 0)",
                vec![batch::text(TASTE_ROWS_LAYOUT_KEY)],
            ),
            batch::exec(
                "UPDATE discover_input_revisions SET revision = ? WHERE fence_key = ?",
                vec![
                    batch::int(TASTE_ROWS_LAYOUT),
                    batch::text(TASTE_ROWS_LAYOUT_KEY),
                ],
            ),
        ]
    }

    /// Every held work's stored title, in work id order, with the works
    /// whose row is wrong (a checksum that does not match, a missing
    /// piece, JSON that does not parse) named instead of read.
    ///
    /// # Errors
    ///
    /// Returns [`crate::LibraryError::Orm`] when a read fails.
    pub(crate) async fn read_taste_rows(&self) -> Result<ReadRows> {
        let mut page = ROWS_PAGE.min(self.result_row_cap());
        let rows = super::keyset::read_keyset_pages(
            self,
            taste_work_rows::Entity::find().filter(taste_work_rows::Column::Held.eq(1)),
            &[taste_work_rows::Column::WorkId],
            &mut page,
        )
        .await?;
        let pieced: Vec<String> = rows
            .iter()
            .filter(|row| row.parts > 1)
            .map(|row| row.work_id.clone())
            .collect();
        let mut later: BTreeMap<String, Vec<taste_work_row_parts::Model>> = BTreeMap::new();
        for piece in find_chunked_paged(
            self,
            &pieced,
            &[
                taste_work_row_parts::Column::WorkId,
                taste_work_row_parts::Column::Seq,
            ],
            |part| {
                taste_work_row_parts::Entity::find()
                    .filter(taste_work_row_parts::Column::WorkId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            later.entry(piece.work_id.clone()).or_default().push(piece);
        }
        let mut out = ReadRows::default();
        for row in rows {
            let mut body = row.body;
            let mut pieces = later.remove(&row.work_id).unwrap_or_default();
            pieces.sort_by_key(|piece| piece.seq);
            for piece in pieces {
                body.push_str(&piece.body);
            }
            let title = (checksum(&body) == row.digest)
                .then(|| serde_json::from_str::<TasteTitle>(&body).ok())
                .flatten()
                .filter(|title| title.work_id == row.work_id);
            match title {
                Some(title) => out.titles.push(title),
                None => out.wrong.push(row.work_id),
            }
        }
        Ok(out)
    }
}

/// The insert of an empty, unstamped row for `work_id` when it has none
/// and the work exists, so the fenced `UPDATE` after it has a row to
/// write.
fn empty_row(work_id: &str) -> bookclerk_plugin_abi::TypedDbStatement {
    batch::exec(
        "INSERT OR IGNORE INTO taste_work_rows \
            (work_id, held, digest, parts, refreshed_at, body) \
         SELECT ?, 0, '', 0, '', '' WHERE EXISTS (SELECT 1 FROM works WHERE id = ?)",
        vec![batch::text(work_id), batch::text(work_id)],
    )
}

/// The delete of `work_id`'s later pieces while its row carries
/// `refreshed_at`.
fn drop_pieces(work_id: &str, refreshed_at: &str) -> bookclerk_plugin_abi::TypedDbStatement {
    batch::exec(
        &format!("DELETE FROM taste_work_row_parts WHERE work_id = ? AND {STAMP_FENCE}"),
        vec![
            batch::text(work_id),
            batch::text(work_id),
            batch::text(refreshed_at),
        ],
    )
}

#[cfg(test)]
#[path = "taste_rows_tests.rs"]
mod tests;
