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
//! - **A refresh that fails after its write is done again.** A write that
//!   no library event announces refreshes the rows itself, in a second
//!   step. It marks the held works it touches (`taste_row_marks`) in its
//!   own batch, and a refresh removes a work's mark in the batch that
//!   writes the work's row. A mark a failed refresh left behind is picked
//!   up by the heartbeat ([`LibraryStore::refresh_marked_taste_rows`]).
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
use super::taste_inputs::{taste_input_bump_when, TasteInputKey};
use super::write_batches::WriteBatches;
use super::LibraryStore;
use crate::entities::{
    editions, expressions, store_listings, taste_row_marks, taste_work_row_parts, taste_work_rows,
};
use crate::error::Result;
use crate::models::TasteTitle;
use crate::store_support::batch;

/// Layout of `taste_work_rows` this binary writes. A library whose rows
/// have no finished build of this layout reads its titles from the model
/// and is rebuilt; bump it when [`TasteTitle`] gains, loses or renames a
/// field, or a field is derived another way.
pub const TASTE_ROWS_LAYOUT: i64 = 3;

/// The `discover_input_revisions` key under which the layout of the last
/// finished build of the rows is kept (0 when there was none).
pub const TASTE_ROWS_LAYOUT_KEY: &str = "*held-layout";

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

/// Most marked works one heartbeat pass refreshes.
const MARKS_PAGE: u64 = 200;

/// The `FROM` and `WHERE` of a select of the held work a listing sells
/// (`x.work_id`): binds the listing id.
const HELD_WORK_OF_LISTING: &str = "FROM store_listings l \
     JOIN editions e ON e.id = l.edition_id \
     JOIN expressions x ON x.id = e.expression_id \
     JOIN taste_work_rows t ON t.work_id = x.work_id \
     WHERE l.id = ? AND t.held = 1";

/// The `FROM` and `WHERE` of a select of a work (`x.work_id`) while
/// somebody holds it: binds the work id.
const HELD_WORK: &str = "FROM taste_work_rows x WHERE x.work_id = ? AND x.held = 1";

/// The statements that mark the held work of `listing_id` for a taste row
/// refresh at `marked_at` ([`mark_time`]), for the batch of a write to the
/// listing, its edition or its store text that no library event
/// announces. A listing whose work nobody holds marks nothing.
///
/// The mark is an upsert pair, and each write gives the mark a new token:
/// a refresh that read the mark before this write committed holds an
/// older token, so it leaves this mark for a later refresh.
pub fn taste_mark_of_listing(
    listing_id: &str,
    marked_at: &str,
) -> [bookclerk_plugin_abi::TypedDbStatement; 2] {
    mark_statements(HELD_WORK_OF_LISTING, listing_id, marked_at)
}

/// The statements that mark `work_id` for a taste row refresh at
/// `marked_at` ([`mark_time`]) when somebody holds it; as
/// [`taste_mark_of_listing`].
pub(crate) fn taste_mark_of_work(
    work_id: &str,
    marked_at: &str,
) -> [bookclerk_plugin_abi::TypedDbStatement; 2] {
    mark_statements(HELD_WORK, work_id, marked_at)
}

/// The mark upsert pair over the works `tail` selects (a `FROM` and
/// `WHERE` naming `x.work_id`, binding `key`).
fn mark_statements(
    tail: &str,
    key: &str,
    marked_at: &str,
) -> [bookclerk_plugin_abi::TypedDbStatement; 2] {
    let token = Uuid::new_v4().simple().to_string();
    [
        batch::exec(
            &format!(
                "UPDATE taste_row_marks SET marked_at = ?, token = ? \
                 WHERE work_id IN (SELECT x.work_id {tail})"
            ),
            vec![
                batch::text(marked_at),
                batch::text(&token),
                batch::text(key),
            ],
        ),
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO taste_row_marks (work_id, marked_at, token) \
                 SELECT x.work_id, ?, ? {tail}"
            ),
            vec![
                batch::text(marked_at),
                batch::text(&token),
                batch::text(key),
            ],
        ),
    ]
}

/// The time a marking write records, in the refresh stamp's format so
/// the two compare as text.
pub fn mark_time() -> String {
    super::library_index::stamp(Utc::now())
}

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

/// The rows as one read found them.
#[derive(Debug, Default)]
pub struct ReadRows {
    /// The titles of the rows that matched their checksum, in work id
    /// order.
    pub titles: Vec<TasteTitle>,
    /// The works whose row did not match its checksum, lacked a piece or
    /// did not parse.
    pub wrong: Vec<String>,
    /// The works whose row says nobody holds them; only a read of changed
    /// rows ([`LibraryStore::read_taste_rows_after`]) finds any.
    pub gone: Vec<String>,
}

impl LibraryStore {
    /// Bytes per piece of a stored title on this store's database plugin.
    #[doc(hidden)]
    pub fn taste_row_piece_bytes(&self) -> usize {
        crate::store_support::chunk_bytes(self.db_capabilities())
            .saturating_sub(PIECE_HEADROOM)
            .max(PIECE_FLOOR)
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
    /// written: a catalog answer nobody holds costs one lookup and gains
    /// no row, and a held work that has no row yet gets one from the
    /// refresh its own event asks for. A work whose title still reads as
    /// its stored checksum moves no counter, and its row is stamped, so
    /// an older refresh that read the work before this write loses to
    /// this one.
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
        use super::library_model::{find_chunked_columns, HeldWorkKey};
        use sea_orm::sea_query::Query;
        use taste_work_rows::Column as T;

        // Follow a listing to its own work (including episodes). A single
        // statement sees one snapshot and never copies store text into the host.
        let mut held: Vec<_> = find_chunked_columns::<taste_work_rows::Entity, HeldWorkKey, _>(
            self,
            listing_ids,
            T::WorkId,
            |row| &row.work_id,
            |part| {
                let listings = Query::select()
                    .column(store_listings::Column::EditionId)
                    .from(store_listings::Entity)
                    .and_where(store_listings::Column::Id.is_in(part.iter().cloned()))
                    .to_owned();
                let recordings = Query::select()
                    .column(editions::Column::ExpressionId)
                    .from(editions::Entity)
                    .and_where(editions::Column::Id.in_subquery(listings))
                    .to_owned();
                let works = Query::select()
                    .column(expressions::Column::WorkId)
                    .from(expressions::Entity)
                    .and_where(expressions::Column::Id.in_subquery(recordings))
                    .to_owned();
                taste_work_rows::Entity::find()
                    .select_only()
                    .column(T::WorkId)
                    .filter(T::Held.ne(0))
                    .filter(T::WorkId.in_subquery(works))
            },
        )
        .await?
        .into_iter()
        .map(|row| row.work_id)
        .collect();
        held.sort_unstable();
        held.dedup();
        self.refresh_taste_work_rows(&held).await
    }

    /// Refreshes the taste rows of `work_ids`: stores each held work's
    /// title and keeps an empty row for a work nobody holds (the row of a
    /// work that is gone went with the work).
    ///
    /// The `*held` counter moves, in the batch that writes the row, for
    /// each work whose held title was added, removed or changed; a work
    /// whose title reads the same as its stored checksum moves nothing.
    /// Whether a title changed is decided inside that batch, against the
    /// row as it stands once the batch holds it, so a refresh that
    /// overlaps another counts what it replaces and not what it read
    /// earlier. The title is written whole each time: a row that changed
    /// since it was read is still replaced.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - The works to refresh, episodes by their own id.
    ///
    /// # Returns
    ///
    /// How many works' held titles were added, removed or changed, going
    /// by the rows as this refresh read them.
    ///
    /// # Errors
    ///
    /// Returns [`crate::LibraryError::Orm`] or a batch error when a read
    /// or write fails.
    pub async fn refresh_taste_work_rows(&self, work_ids: &[String]) -> Result<u64> {
        let ids: Vec<String> = work_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Ok(0);
        }
        // Read before the works: a mark this refresh removes is one whose
        // write committed before the works were read.
        let marks = self.taste_row_mark_tokens(&ids).await?;
        self.refresh_taste_work_rows_seeing(&ids, &marks).await
    }

    /// The tokens of the marks on `work_ids`, by work id.
    #[doc(hidden)]
    pub async fn taste_row_mark_tokens(&self, work_ids: &[String]) -> Result<BTreeMap<String, String>> {
        Ok(find_chunked(self, work_ids, |part| {
            taste_row_marks::Entity::find()
                .filter(taste_row_marks::Column::WorkId.is_in(part.iter().cloned()))
        })
        .await?
        .into_iter()
        .map(|mark| (mark.work_id, mark.token))
        .collect())
    }

    /// [`Self::refresh_taste_work_rows`] of the distinct, non-empty `ids`,
    /// removing only the marks that still carry the tokens in `marks`,
    /// which were read before the works.
    #[doc(hidden)]
    pub async fn refresh_taste_work_rows_seeing(
        &self,
        ids: &[String],
        marks: &BTreeMap<String, String>,
    ) -> Result<u64> {
        // Stamped before anything is read, so a refresh that read the
        // works later always wins.
        let refreshed_at = super::library_index::stamp(Utc::now());
        let stored = self.stored_taste_heads(ids).await?;
        let mut titles: BTreeMap<String, TasteTitle> = self
            .taste_titles_of(ids)
            .await?
            .into_iter()
            .map(|title| (title.work_id.clone(), title))
            .collect();
        let width = self.taste_row_piece_bytes();
        let mut plan = WriteBatches::new(self.db_capabilities(), "taste row");
        let mut batches = Vec::new();
        let mut changed = 0_u64;
        for work_id in ids {
            let write = titles.remove(work_id).as_ref().map(encode).transpose()?;
            let before = stored.get(work_id);
            let moves = match (&write, before) {
                (Some((_, digest)), Some(head)) => !head.held || head.digest != *digest,
                (Some(_), None) => true,
                (None, Some(head)) => head.held,
                (None, None) => false,
            };
            changed += u64::from(moves);
            // The row's statements, which share a batch, and the later
            // pieces' after them. The batch first takes the row (the
            // insert makes one for a work that has none; a work that is
            // gone gets none, its row went with it), then counts the
            // change against the row as it stands and marks the row with
            // the counter's new value (`rev`), then writes it: the counter
            // row is locked after the taste row, and no reader sees one
            // without the other.
            let mut group = vec![
                empty_row(work_id),
                batch::exec(
                    "UPDATE taste_work_rows SET parts = parts WHERE work_id = ?",
                    vec![batch::text(work_id)],
                ),
            ];
            // This refresh read the work after the write that left the
            // mark it read; a later write has given the mark a new token.
            if let Some(token) = marks.get(work_id) {
                group.push(batch::exec(
                    "DELETE FROM taste_row_marks WHERE work_id = ? AND token = ?",
                    vec![batch::text(work_id), batch::text(token)],
                ));
            }
            let mut pieces = Vec::new();
            match &write {
                None => {
                    // Nobody holds the work.
                    group.extend(taste_input_bump_when(
                        TasteInputKey::Held,
                        "EXISTS (SELECT 1 FROM taste_work_rows \
                            WHERE work_id = ? AND refreshed_at <= ? AND held = 1)",
                        vec![batch::text(work_id), batch::text(&refreshed_at)],
                    ));
                    group.push(stamp_rev(work_id, &refreshed_at, "held = 1", Vec::new()));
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
                    let cut = crate::store_support::json::cut(body, width);
                    group.extend(taste_input_bump_when(
                        TasteInputKey::Held,
                        "EXISTS (SELECT 1 FROM taste_work_rows \
                            WHERE work_id = ? AND refreshed_at <= ? \
                              AND NOT (held = 1 AND digest = ?))",
                        vec![
                            batch::text(work_id),
                            batch::text(&refreshed_at),
                            batch::text(digest),
                        ],
                    ));
                    group.push(stamp_rev(
                        work_id,
                        &refreshed_at,
                        "NOT (held = 1 AND digest = ?)",
                        vec![batch::text(digest)],
                    ));
                    let parts = i64::try_from(cut.len()).unwrap_or(i64::MAX);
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

    /// Refreshes the taste rows of works a write marked
    /// (`taste_row_marks`) no later than `cutoff` and no refresh
    /// has caught up with since: the refresh that followed the write
    /// failed after the write committed. The heartbeat runs it with a
    /// cutoff a minute back, so a refresh still on its way is not
    /// repeated.
    ///
    /// Each refresh removes its works' marks in the batches that write
    /// their rows, so a work refreshed here is not refreshed again.
    ///
    /// # Arguments
    ///
    /// * `cutoff` - Only marks written at or before this time.
    ///
    /// # Returns
    ///
    /// How many marked works were refreshed (at most a page of them per
    /// call).
    ///
    /// # Errors
    ///
    /// As [`Self::refresh_taste_work_rows`].
    pub async fn refresh_marked_taste_rows(&self, cutoff: chrono::DateTime<Utc>) -> Result<usize> {
        use sea_orm::QueryOrder;
        let cutoff = super::library_index::stamp(cutoff);
        let page = MARKS_PAGE.min(super::keyset::result_page(self));
        let marked: Vec<String> = taste_row_marks::Entity::find()
            .filter(taste_row_marks::Column::MarkedAt.lte(cutoff))
            .order_by_asc(taste_row_marks::Column::MarkedAt)
            .limit(page)
            .all(self.db())
            .await
            .map_err(crate::error::LibraryError::Orm)?
            .into_iter()
            .map(|row| row.work_id)
            .collect();
        if marked.is_empty() {
            return Ok(0);
        }
        tracing::info!(
            works = marked.len(),
            "refreshing taste rows a failed refresh left behind"
        );
        self.refresh_taste_work_rows(&marked).await?;
        Ok(marked.len())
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
                .column(taste_work_rows::Column::Rev)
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
    #[doc(hidden)]
    pub async fn read_taste_rows(&self) -> Result<ReadRows> {
        self.taste_rows_where(taste_work_rows::Column::Held.eq(1))
            .await
    }

    /// The rows whose held title was added, removed or changed after the
    /// `*held` counter read `rev`: the titles now held, the works no
    /// longer held ([`ReadRows::gone`]) and the works whose row is wrong.
    ///
    /// The cost follows what changed, not the library: the rows are found
    /// through the index on `rev`.
    ///
    /// # Arguments
    ///
    /// * `rev` - A value the `*held` counter had; rows marked above it
    ///   are read.
    ///
    /// # Errors
    ///
    /// Returns [`crate::LibraryError::Orm`] when a read fails.
    #[doc(hidden)]
    pub async fn read_taste_rows_after(&self, rev: i64) -> Result<ReadRows> {
        self.taste_rows_where(taste_work_rows::Column::Rev.gt(rev))
            .await
    }

    /// The rows `filter` keeps, read in keyset pages with their later
    /// pieces and sorted into held titles, unheld works and wrong rows.
    ///
    /// # Errors
    ///
    /// Returns [`crate::LibraryError::Orm`] when a read fails.
    async fn taste_rows_where(&self, filter: sea_orm::sea_query::SimpleExpr) -> Result<ReadRows> {
        let mut page = ROWS_PAGE.min(self.result_row_cap());
        let rows = super::keyset::read_keyset_pages(
            self,
            taste_work_rows::Entity::find().filter(filter),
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
            if row.held == 0 {
                out.gone.push(row.work_id);
                continue;
            }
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

/// The statements that count the join of another work into `survivor` as a
/// change of `survivor`'s row, for the end of the batch that joins them
/// (`store::work_join`).
///
/// The joined work's row goes with the work, so a read of changed rows
/// cannot find it. It finds `survivor`'s instead, made here when there is
/// none, and learns from `entity_merges` which works were joined into it.
/// The row's title stays as it is until the refresh that follows the join.
///
/// # Arguments
///
/// * `survivor` - The work that stays.
/// * `joined` - A SQL condition that holds when the batch joined the works,
///   binding one text value.
/// * `join_id` - The value `joined` binds.
pub(crate) fn taste_row_of_joined(
    survivor: &str,
    joined: &str,
    join_id: &str,
) -> Vec<bookclerk_plugin_abi::TypedDbStatement> {
    // The row before the counter, as a refresh takes them.
    let mut out = vec![
        empty_row(survivor),
        batch::exec(
            "UPDATE taste_work_rows SET parts = parts WHERE work_id = ?",
            vec![batch::text(survivor)],
        ),
    ];
    out.extend(taste_input_bump_when(
        TasteInputKey::Held,
        joined,
        vec![batch::text(join_id)],
    ));
    out.push(batch::exec(
        &format!(
            "UPDATE taste_work_rows SET rev = \
                (SELECT revision FROM discover_input_revisions WHERE fence_key = ?) \
             WHERE work_id = ? AND {joined}"
        ),
        vec![
            batch::text(TasteInputKey::Held.as_str()),
            batch::text(survivor),
            batch::text(join_id),
        ],
    ));
    out
}

/// The mark of the `*held` counter's value on `work_id`'s row, for a batch
/// that just counted a change of the row's held title: `rev` becomes what
/// the counter reads now while the row is stamped no later than
/// `refreshed_at` and `condition` holds.
///
/// `condition` and the stamp are the ones the counter's own bump was
/// decided on, and this runs before the row's write, so the mark moves
/// exactly when the counter did.
///
/// # Arguments
///
/// * `work_id` - The work whose row is marked.
/// * `refreshed_at` - The writing refresh's stamp.
/// * `condition` - A SQL condition over the row's columns as they stand.
/// * `binds` - The condition's binds, in order.
fn stamp_rev(
    work_id: &str,
    refreshed_at: &str,
    condition: &str,
    binds: Vec<bookclerk_plugin_abi::DbValue>,
) -> bookclerk_plugin_abi::TypedDbStatement {
    let mut values = vec![
        batch::text(TasteInputKey::Held.as_str()),
        batch::text(work_id),
        batch::text(refreshed_at),
    ];
    values.extend(binds);
    batch::exec(
        &format!(
            "UPDATE taste_work_rows SET rev = \
                (SELECT revision FROM discover_input_revisions WHERE fence_key = ?) \
             WHERE work_id = ? AND refreshed_at <= ? AND {condition}"
        ),
        values,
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
