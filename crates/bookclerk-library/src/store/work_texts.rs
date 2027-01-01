//! A work's long texts (description, subjects, categories) stored in pieces
//! when they do not fit its row on the database plugin.
//!
//! A text goes to `work_text_parts` when it is wider than one piece the
//! plugin carries (the smallest of its cell, statement and result limits)
//! or when keeping it inline would make the work's row wider than one
//! reply. Its own column then holds an empty string, and the row's
//! `text_version` names the pieces. Writes stage the pieces under a new
//! version first, then change the row with a compare-and-swap on its
//! `updated_at` and `text_version` that also requires every staged piece
//! to still be there. The same batch drops the version the row replaced
//! and, when the swap lost, the version it staged, each only while no row
//! names it; a write whose swap fails drops its staged version the same
//! guarded way. Pieces of a named version are never dropped and a swap
//! never names a version missing pieces, so a row never names pieces that
//! are gone, even when a swap the caller gave up on lands after the
//! clean-up, and a write that loses never touches another writer's staged
//! pieces. Readers join the pieces again
//! with [`LibraryStore::complete_work_texts`] and accept them only while
//! the row still names their version.
//!
//! A write that stops between staging and its swap (a crash or a failed
//! batch it could not clean up) leaves its staged pieces unnamed; they
//! take space but are never read.
//!
//! On a plugin without cell or result caps (the first-party SQLite one)
//! every text stays inline and nothing here changes what is stored.

use std::collections::BTreeMap;

use bookclerk_plugin_abi::TypedDbStatement;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, Value};

use super::chapters::edition_field_event;
use super::library_model::find_chunked_paged;
use super::write_batches::WriteBatches;
use super::{now_str, LibraryStore};
use crate::entities::{work_text_parts, works};
use crate::error::{LibraryError, Result};
use crate::store_support::{batch, bump_if_any, LiveTopic};

/// Room a work row takes in a reply beside its text columns: the reply's
/// framing and the column names.
const ROW_OVERHEAD: usize = 512;

/// Times a read or a write starts again when a concurrent write of the same
/// work replaced its texts in between.
const ATTEMPTS: usize = 3;

/// The long texts a work row carries, in the order they are placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TextField {
    /// `works.description`.
    Description,
    /// `works.subjects`.
    Subjects,
    /// `works.categories`.
    Categories,
}

impl TextField {
    /// Every field, in placement order.
    const ALL: [Self; 3] = [Self::Description, Self::Subjects, Self::Categories];

    /// The stored `work_text_parts.field` value.
    fn as_str(self) -> &'static str {
        match self {
            Self::Description => "description",
            Self::Subjects => "subjects",
            Self::Categories => "categories",
        }
    }

    /// Parses a stored `work_text_parts.field` value.
    fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.as_str() == value)
    }

    /// This field's value in `row`, to replace.
    fn of_mut(self, row: &mut works::Model) -> &mut Option<String> {
        match self {
            Self::Description => &mut row.description,
            Self::Subjects => &mut row.subjects,
            Self::Categories => &mut row.categories,
        }
    }
}

/// The values one write gives a work's texts and cover.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkTexts {
    /// Blurb or synopsis.
    pub description: Option<String>,
    /// Subject tags (serialized).
    pub subjects: Option<String>,
    /// Category labels (serialized).
    pub categories: Option<String>,
    /// HTTPS cover URL.
    pub cover_url: Option<String>,
}

impl WorkTexts {
    /// This write's value for `field`.
    fn field(&self, field: TextField) -> &Option<String> {
        match field {
            TextField::Description => &self.description,
            TextField::Subjects => &self.subjects,
            TextField::Categories => &self.categories,
        }
    }
}

/// Where one write puts a work's texts: the column values, the version
/// that names the pieces, and the piece inserts to run first.
struct Placed {
    /// The column values, with an empty string for a text in pieces.
    columns: BTreeMap<TextField, Option<String>>,
    /// The new `text_version`, `None` when every text is inline.
    version: Option<String>,
    /// One insert per piece.
    inserts: Vec<TypedDbStatement>,
}

/// The swap that names a work's new texts, only over the row the write
/// read.
///
/// It names the new version only while all its pieces are stored, so a swap
/// that lands after its own clean-up changes nothing.
pub const PUBLISH_SQL: &str = "UPDATE works SET description = ?, subjects = ?, categories = ?, \
     cover_url = ?, text_version = ?, updated_at = ? \
     WHERE id = ? AND updated_at = ? AND COALESCE(text_version, '') = ? \
     AND (SELECT COUNT(*) FROM work_text_parts WHERE work_id = ? AND version = ?) = ?";

/// Room in the publication batch for the statement that drops unnamed
/// versions: its SQL and its binds.
const DROP_ROOM: usize = 512;

/// Room in the publication batch for the event a changed search text
/// publishes: its SQL and its binds.
const EVENT_ROOM: usize = 2_048;

/// The first changed search field. One event refreshes the whole work,
/// with the description taking precedence for existing subscribers.
fn changed_text(row: &works::Model, texts: &WorkTexts) -> Option<TextField> {
    if row.description != texts.description {
        Some(TextField::Description)
    } else if row.subjects != texts.subjects {
        Some(TextField::Subjects)
    } else if row.categories != texts.categories {
        Some(TextField::Categories)
    } else {
        None
    }
}

/// Bytes `value` takes in a cell, unescaped.
fn width(value: Option<&str>) -> usize {
    value.map_or(0, str::len)
}

/// Bytes `value` takes in a reply, where a read counts each text as an
/// escaped JSON string: a quote or backslash costs two bytes and a control
/// character up to six.
fn encoded_width(value: Option<&str>) -> usize {
    value.map_or(0, |text| {
        text.chars()
            .map(|c| match c {
                '"' | '\\' | '\n' | '\r' | '\t' | '\u{08}' | '\u{0c}' => 2,
                c if u32::from(c) < 0x20 => 6,
                c => c.len_utf8(),
            })
            .sum::<usize>()
            .saturating_add(2)
    })
}

impl LibraryStore {
    /// Replaces the long texts of every row in `rows` that keeps them in
    /// pieces with the joined text.
    ///
    /// Pieces are read in keyset pages sized to the database plugin's
    /// result limits, then the rows are read again: a row's pieces are
    /// taken only while it still names their version, so pages read across
    /// a concurrent swap are never mixed. A row a concurrent write changed
    /// is completed from its new version, up to a few times.
    ///
    /// # Errors
    ///
    /// Returns the database error, or [`LibraryError::Unavailable`] when
    /// concurrent writes kept replacing a work's texts while it was read.
    #[doc(hidden)]
    pub async fn complete_work_texts(&self, rows: &mut [works::Model]) -> Result<()> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let pieced: Vec<usize> = (0..rows.len())
                .filter(|&at| rows[at].text_version.is_some())
                .collect();
            if pieced.is_empty() {
                return Ok(());
            }
            let ids: Vec<String> = pieced
                .iter()
                .map(|&at| rows[at].id.clone())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            let mut by_version: BTreeMap<(String, String), Vec<work_text_parts::Model>> =
                BTreeMap::new();
            for piece in self.read_text_parts(&ids).await? {
                by_version
                    .entry((piece.work_id.clone(), piece.version.clone()))
                    .or_default()
                    .push(piece);
            }
            // Read the rows again: pieces count only for the version a row
            // still names, since a named version's pieces are never dropped.
            let fresh: BTreeMap<String, works::Model> =
                super::library_model::find_chunked::<works::Entity, _>(self, &ids, |part| {
                    works::Entity::find().filter(works::Column::Id.is_in(part.iter().cloned()))
                })
                .await?
                .into_iter()
                .map(|row| (row.id.clone(), row))
                .collect();
            let mut stale: Vec<usize> = Vec::new();
            for at in pieced {
                let row = &mut rows[at];
                let version = row.text_version.clone().unwrap_or_default();
                let named = fresh
                    .get(&row.id)
                    .is_some_and(|now| now.text_version.as_deref() == Some(version.as_str()));
                let texts = by_version
                    .get(&(row.id.clone(), version))
                    .filter(|_| named)
                    .and_then(|run| joined(run));
                match texts {
                    Some(texts) if !texts.is_empty() => {
                        for (field, text) in texts {
                            *field.of_mut(row) = Some(text);
                        }
                        row.text_version = None;
                    }
                    _ => stale.push(at),
                }
            }
            if stale.is_empty() {
                return Ok(());
            }
            if attempt >= ATTEMPTS {
                return Err(LibraryError::Unavailable(format!(
                    "the texts of work {} kept changing while they were read",
                    rows[stale[0]].id
                )));
            }
            // A later write replaced these texts: start from the new rows.
            for at in stale {
                if let Some(row) = fresh.get(&rows[at].id) {
                    rows[at] = row.clone();
                }
            }
        }
    }

    /// Every stored piece of the works `ids`, in key order.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn read_text_parts(&self, ids: &[String]) -> Result<Vec<work_text_parts::Model>> {
        find_chunked_paged(
            self,
            ids,
            &[
                work_text_parts::Column::WorkId,
                work_text_parts::Column::Version,
                work_text_parts::Column::Field,
                work_text_parts::Column::Seq,
            ],
            |part| {
                work_text_parts::Entity::find()
                    .filter(work_text_parts::Column::WorkId.is_in(part.iter().cloned()))
            },
        )
        .await
    }

    /// Rewrites one work's texts and cover to what `merge` makes of the
    /// stored ones, placing each text inline or in pieces for the database
    /// plugin.
    ///
    /// `merge` sees the work's row with its texts completed and answers the
    /// values to store, or `None` to leave the work as it is. The row
    /// changes only if no other write changed it since it was read; when
    /// one did, the work is read and merged again, up to a few times.
    ///
    /// # Arguments
    ///
    /// * `work_id` - The work to rewrite.
    /// * `merge` - The values to store, given the stored row.
    ///
    /// # Returns
    ///
    /// `false` when the work does not exist.
    ///
    /// # Errors
    ///
    /// Returns the database error, or [`LibraryError::Conflict`] when other
    /// writes kept changing the work.
    #[doc(hidden)]
    pub async fn update_work_texts<F>(&self, work_id: &str, merge: F) -> Result<bool>
    where
        F: Fn(&works::Model) -> Option<WorkTexts>,
    {
        for _ in 0..ATTEMPTS {
            let Some(row) = works::Entity::find_by_id(work_id.to_string())
                .one(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?
            else {
                return Ok(false);
            };
            let mut completed = [row.clone()];
            self.complete_work_texts(&mut completed).await?;
            let [completed] = completed;
            let Some(texts) = merge(&completed) else {
                return Ok(true);
            };
            // Compare complete values, even for a text stored in pieces.
            // Keep the original version and timestamp for the guarded swap.
            let row = works::Model {
                description: completed.description,
                subjects: completed.subjects,
                categories: completed.categories,
                ..row
            };
            if self.swap_work_texts(&row, &texts).await? {
                return Ok(true);
            }
        }
        Err(LibraryError::Conflict(format!(
            "work {work_id} kept changing while its texts were written"
        )))
    }

    /// [`Self::update_work_texts`] for many works at once: their rows are
    /// read together, and the works whose texts fit their row share write
    /// batches sized from the database plugin's limits.
    ///
    /// A work whose texts are or would be in pieces, one another write
    /// changed since it was read, and one whose shared batch failed are
    /// rewritten on their own.
    ///
    /// # Arguments
    ///
    /// * `changes` - What to write, by work id; a work no longer stored is
    ///   skipped.
    /// * `merge` - The values to store given the stored row and the work's
    ///   change, or `None` to leave the work as it is.
    ///
    /// # Errors
    ///
    /// As [`Self::update_work_texts`], for the first work that failed on its
    /// own; the others are still written.
    #[doc(hidden)]
    pub async fn update_many_work_texts<C, F>(
        &self,
        changes: &BTreeMap<String, C>,
        merge: F,
    ) -> Result<()>
    where
        F: Fn(&works::Model, &C) -> Option<WorkTexts>,
    {
        let ids: Vec<String> = changes.keys().cloned().collect();
        let rows = super::library_model::find_chunked::<works::Entity, _>(self, &ids, |part| {
            works::Entity::find().filter(works::Column::Id.is_in(part.iter().cloned()))
        })
        .await?;
        let mut shared = super::write_batches::CountedBatches::new(WriteBatches::new(
            self.db_capabilities(),
            "work text",
        ));
        let mut placeable = Vec::new();
        let mut alone: Vec<String> = Vec::new();
        for row in rows {
            if row.text_version.is_some() {
                alone.push(row.id);
                continue;
            }
            let Some(texts) = changes.get(&row.id).and_then(|change| merge(&row, change)) else {
                continue;
            };
            let placed = self.place_work_texts(&row, &texts);
            if placed.version.is_some() {
                alone.push(row.id);
                continue;
            }
            placeable.push((row, texts, placed));
        }
        let changed: Vec<String> = placeable
            .iter()
            .filter(|(row, texts, _)| changed_text(row, texts).is_some())
            .map(|(row, _, _)| row.id.clone())
            .collect();
        let announced = self.announced_editions_of_works(&changed).await?;
        let mut writing: Vec<String> = Vec::new();
        for (row, texts, placed) in placeable {
            let edition_id = announced.get(&row.id).map(String::as_str);
            let (statements, swap_at) = publish_statements(&row, &texts, &placed, 0, edition_id);
            // Texts that fit one request but not a shared batch.
            if shared.push_group(statements, swap_at).is_err() {
                alone.push(row.id);
                continue;
            }
            writing.push(row.id);
        }
        let mut works = writing.into_iter();
        for (statements, swaps) in shared.finish() {
            let operation_id = format!("work-texts-{}", uuid::Uuid::new_v4());
            let reply = self
                .execute_host_batch(batch::request(&operation_id, statements))
                .await;
            // A batch the database refused may hold one work it cannot
            // take: the others still get their texts, one by one.
            alone.extend(
                swaps
                    .into_iter()
                    .zip(&mut works)
                    .filter(|(swap, _)| match &reply {
                        Ok(reply) => batch::rows_affected(reply, *swap) == 0,
                        Err(_) => true,
                    })
                    .map(|(_, work_id)| work_id),
            );
        }
        let mut failed = None;
        for work_id in alone {
            let Some(change) = changes.get(&work_id) else {
                continue;
            };
            if let Err(err) = self
                .update_work_texts(&work_id, |row| merge(row, change))
                .await
            {
                failed.get_or_insert(err);
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// An edition of `work_id`, or of an episode of it, that someone holds:
    /// what an event about the work's own texts names. `None` for a work
    /// the library only knows of, whose texts no index or plugin follows.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn held_edition_of_work(&self, work_id: &str) -> Result<Option<String>> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT e.id AS edition_id FROM works w \
             JOIN expressions x ON x.work_id = w.id \
             JOIN editions e ON e.expression_id = x.id \
             JOIN store_listings l ON l.edition_id = e.id \
             JOIN holdings h ON h.listing_id = l.id \
             WHERE w.id = ? OR w.parent_work_id = ? \
             ORDER BY e.id LIMIT 1",
            [Value::from(work_id), Value::from(work_id)],
        )
        .await
        .map_err(LibraryError::from_db_err)?;
        rows.first()
            .map(|row| {
                row.try_get("", "edition_id")
                    .map_err(LibraryError::from_db_err)
            })
            .transpose()
    }

    /// [`Self::held_edition_of_work`] for many works at once, by work id; a
    /// work nobody holds is left out.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn announced_editions_of_works(&self, ids: &[String]) -> Result<BTreeMap<String, String>> {
        // The works themselves, then the works they are the parent of: one
        // statement with an `OR` would not use an index on every engine.
        let mut held: BTreeMap<String, String> = BTreeMap::new();
        for owner in ["id", "parent_work_id"] {
            let sql = |count: usize| {
                format!(
                    "SELECT w.{owner} AS work_id, MIN(e.id) AS edition_id FROM works w \
                     JOIN expressions x ON x.work_id = w.id \
                     JOIN editions e ON e.expression_id = x.id \
                     JOIN store_listings l ON l.edition_id = e.id \
                     JOIN holdings h ON h.listing_id = l.id \
                     WHERE w.{owner} IN ({}) GROUP BY w.{owner}",
                    vec!["?"; count].join(", ")
                )
            };
            let mut width = self.wide_lookup_chunk();
            // At most one row an id.
            let rows = self.db_capabilities().max_result_rows;
            if rows > 0 {
                width = width.min(usize::try_from(rows).unwrap_or(usize::MAX));
            }
            let found = super::library_model::read_in_chunks(
                ids,
                width,
                |part| {
                    let binds = part.iter().map(|id| batch::text(id)).collect();
                    let most = u32::try_from(part.len()).unwrap_or(u32::MAX);
                    self.admits_read(&batch::query(&sql(part.len()), binds, most))
                },
                |part| {
                    let binds: Vec<Value> = part.iter().map(|id| Value::from(id.as_str())).collect();
                    let sql = sql(part.len());
                    async move {
                        bookclerk_db_exec::query_canonical(self.db(), &sql, binds)
                            .await?
                            .iter()
                            .map(|row| {
                                let work_id: String = row.try_get("", "work_id")?;
                                let edition_id: String = row.try_get("", "edition_id")?;
                                Ok((work_id, edition_id))
                            })
                            .collect()
                    }
                },
            )
            .await?;
            for (work_id, edition_id) in found {
                held.entry(work_id)
                    .and_modify(|first| {
                        if edition_id < *first {
                            first.clone_from(&edition_id);
                        }
                    })
                    .or_insert(edition_id);
            }
        }
        Ok(held)
    }

    /// Writes `texts` over `row`, as stored when read, if it is unchanged.
    ///
    /// A changed text of a held work is announced in the same batch with
    /// an `edition_updated` event, so the search index of every node reads
    /// it.
    ///
    /// # Returns
    ///
    /// `false` when another write changed the row first; the pieces this
    /// write staged are dropped.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    #[doc(hidden)]
    pub async fn swap_work_texts(&self, row: &works::Model, texts: &WorkTexts) -> Result<bool> {
        let announced = if changed_text(row, texts).is_some() {
            self.held_edition_of_work(&row.id).await?
        } else {
            None
        };
        let mut placed = self.place_work_texts(row, texts);
        let mut batches = WriteBatches::new(self.db_capabilities(), "work text piece")
            .folding_repeats(self.db_capabilities());
        let mut staged = Vec::new();
        let pieces = placed.inserts.len();
        for insert in std::mem::take(&mut placed.inserts) {
            staged.extend(batches.push(insert)?);
        }
        staged.extend(batches.finish());
        for statements in staged {
            let operation_id = format!("work-text-parts-{}", uuid::Uuid::new_v4());
            if let Err(err) = self
                .execute_host_batch(batch::request(&operation_id, statements))
                .await
            {
                self.drop_staged_version(row, placed.version.as_deref())
                    .await;
                return Err(err);
            }
        }
        let operation_id = format!("work-texts-{}", uuid::Uuid::new_v4());
        let (statements, swap_at) =
            publish_statements(row, texts, &placed, pieces, announced.as_deref());
        match self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await
        {
            Ok(reply) => Ok(batch::rows_affected(&reply, swap_at) > 0),
            Err(err) => {
                // The publication either never applied or applied with its
                // reply lost; the guarded drop keeps the version only in the
                // second case, where the row names it.
                self.drop_staged_version(row, placed.version.as_deref())
                    .await;
                Err(err)
            }
        }
    }

    /// Drops the pieces this write staged under `version` unless a row now
    /// names them, on a best-effort basis.
    ///
    /// A failed clean-up leaves only unnamed pieces, which are never read.
    ///
    /// # Arguments
    ///
    /// * `row` - The work row the write targeted.
    /// * `version` - The version the write staged, if its texts were pieced.
    async fn drop_staged_version(&self, row: &works::Model, version: Option<&str>) {
        let Some(version) = version else {
            return;
        };
        let operation_id = format!("work-text-parts-drop-{}", uuid::Uuid::new_v4());
        let _ = self
            .execute_host_batch(batch::request(
                &operation_id,
                drop_unnamed_versions(&row.id, &[version]),
            ))
            .await;
    }

    /// Places `texts` for `row`: inline while each fits one piece and the
    /// row, with its texts escaped as a reply carries them, still fits one
    /// reply; the rest in pieces under a new version.
    fn place_work_texts(&self, row: &works::Model, texts: &WorkTexts) -> Placed {
        let caps = self.db_capabilities();
        let piece = crate::store_support::chunk_bytes(caps);
        // The other columns, the version a pieced row names and its new
        // `updated_at` (64 bytes each at most), and the reply's framing.
        let fixed = [
            row.id.as_str(),
            row.kind.as_str(),
            row.title.as_str(),
            row.match_key.as_str(),
            row.parent_work_id.as_deref().unwrap_or_default(),
            texts.cover_url.as_deref().unwrap_or_default(),
            row.created_at.as_str(),
            row.updated_at.as_str(),
        ]
        .iter()
        .map(|value| encoded_width(Some(value)))
        .sum::<usize>()
        .saturating_add(2 * 64 + ROW_OVERHEAD);
        // The inline texts travel escaped twice: in the swap statement,
        // under the payload and request caps, and in every later read of
        // the row, under the result cap. The host refuses a plugin whose
        // caps are below its minimums, so none is zero.
        let cap = |limit: u32, used: usize| {
            usize::try_from(limit)
                .unwrap_or(usize::MAX)
                .saturating_sub(used)
        };
        // The stamped browse-revision update shares a covering write's
        // publication batch. Leave space for its statement, work id and stamp.
        let cover_bump_room = if row.cover_url != texts.cover_url {
            512 + row.id.len()
        } else {
            0
        };
        let event_room = if changed_text(row, texts).is_some() {
            EVENT_ROOM
        } else {
            0
        };
        let mut budget = [
            cap(caps.max_result_bytes, 0),
            cap(caps.max_payload_bytes, PUBLISH_SQL.len()),
            cap(
                caps.max_request_bytes,
                PUBLISH_SQL.len() + DROP_ROOM + cover_bump_room + event_room,
            ),
        ]
        .into_iter()
        .fold(usize::MAX, usize::min)
        .saturating_sub(fixed);
        // The narrowest texts are kept inline first, so as many as fit stay
        // in the row.
        let mut order = TextField::ALL;
        order.sort_by_key(|&field| encoded_width(texts.field(field).as_deref()));
        let mut columns = BTreeMap::new();
        let mut pieced = Vec::new();
        for field in order {
            let value = texts.field(field);
            // The cell cap counts the text as stored; the reply cap counts
            // it escaped.
            let encoded = encoded_width(value.as_deref());
            if width(value.as_deref()) <= piece && encoded <= budget {
                budget -= encoded;
                columns.insert(field, value.clone());
            } else {
                columns.insert(field, Some(String::new()));
                pieced.push(field);
            }
        }
        if pieced.is_empty() {
            return Placed {
                columns,
                version: None,
                inserts: Vec::new(),
            };
        }
        let version = uuid::Uuid::new_v4().simple().to_string();
        let mut inserts = Vec::new();
        for field in pieced {
            let text = texts.field(field).as_deref().unwrap_or_default();
            let cut = crate::store_support::json::cut(text, piece);
            let parts = i64::try_from(cut.len()).unwrap_or(i64::MAX);
            for (seq, body) in (0_i64..).zip(cut) {
                inserts.push(batch::exec(
                    "INSERT OR IGNORE INTO work_text_parts \
                     (work_id, version, field, seq, parts, body) VALUES (?, ?, ?, ?, ?, ?)",
                    vec![
                        batch::text(&row.id),
                        batch::text(&version),
                        batch::text(field.as_str()),
                        batch::int(seq),
                        batch::int(parts),
                        batch::text(body),
                    ],
                ));
            }
        }
        Placed {
            columns,
            version: Some(version),
            inserts,
        }
    }
}

/// The publication batch of one work's `texts`, `placed` over the `row` that
/// was read, with the position of its swap ([`PUBLISH_SQL`]).
///
/// # Arguments
///
/// * `pieces` - How many piece rows were staged under the placed version.
/// * `announced` - The edition whose `edition_updated` event tells of a
///   changed text; `None` when there is nothing to tell.
fn publish_statements(
    row: &works::Model,
    texts: &WorkTexts,
    placed: &Placed,
    pieces: usize,
    announced: Option<&str>,
) -> (Vec<TypedDbStatement>, usize) {
    let column = |field: TextField| {
        batch::text_opt(
            placed
                .columns
                .get(&field)
                .and_then(|value| value.as_deref()),
        )
    };
    let mut statements: Vec<TypedDbStatement> = lock_versions(
        &row.id,
        &placed.version.as_deref().into_iter().collect::<Vec<_>>(),
    )
    .into_iter()
    .collect();
    let swap_at = statements.len();
    let stamp = now_str();
    statements.push(batch::exec(
        PUBLISH_SQL,
        vec![
            column(TextField::Description),
            column(TextField::Subjects),
            column(TextField::Categories),
            batch::text_opt(texts.cover_url.as_deref()),
            batch::text_opt(placed.version.as_deref()),
            batch::text(&stamp),
            batch::text(&row.id),
            batch::text(&row.updated_at),
            batch::text(row.text_version.as_deref().unwrap_or_default()),
            batch::text(&row.id),
            batch::text(placed.version.as_deref().unwrap_or_default()),
            batch::int(i64::try_from(pieces).unwrap_or(i64::MAX)),
        ],
    ));
    let versions: Vec<&str> = [row.text_version.as_deref(), placed.version.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    statements.extend(drop_unnamed_versions(&row.id, &versions));
    if row.cover_url != texts.cover_url {
        // Summaries read the work cover directly. A reader must see the
        // new cover and its revision together, including when a later
        // enrichment step fails. A losing compare-and-swap bumps neither.
        statements.push(bump_if_any(
            LiveTopic::Library,
            batch::query(
                "SELECT 1 FROM works WHERE id = ? AND updated_at = ?",
                vec![batch::text(&row.id), batch::text(&stamp)],
                1,
            ),
        ));
    }
    if let (Some(edition_id), Some(field)) = (announced, changed_text(row, texts)) {
        statements.push(edition_field_event(
            edition_id,
            field.as_str(),
            field.as_str(),
            &stamp,
            "EXISTS (SELECT 1 FROM works WHERE id = ? AND updated_at = ?)",
            &[batch::text(&row.id), batch::text(&stamp)],
        ));
    }
    (statements, swap_at)
}

/// Drops the pieces of `work_id`'s texts under `versions` that its row
/// does not name: the version a swap replaced, and the version a write
/// staged when its swap lost. A version the row names is kept, and so is
/// every other version, which another write may be staging.
///
/// # Returns
///
/// The statements that lock the versions' pieces and then drop the unnamed
/// ones; none when there is no version to drop.
fn drop_unnamed_versions(work_id: &str, versions: &[&str]) -> Vec<TypedDbStatement> {
    let Some(lock) = lock_versions(work_id, versions) else {
        return Vec::new();
    };
    let mut binds = vec![batch::text(work_id)];
    binds.extend(versions.iter().map(|version| batch::text(version)));
    binds.push(batch::text(work_id));
    let marks = vec!["?"; versions.len()].join(", ");
    vec![
        lock,
        batch::exec(
            &format!(
                "DELETE FROM work_text_parts WHERE work_id = ? AND version IN ({marks}) \
                 AND version NOT IN \
                 (SELECT text_version FROM works WHERE id = ? AND text_version IS NOT NULL)"
            ),
            binds,
        ),
    ]
}

/// Locks the pieces of `versions` for the rest of the batch, so a swap
/// naming one of them and a drop of it never overlap.
///
/// The swap and the drop each take these locks in a statement of their own
/// before the statement that decides, so on an engine that reads each
/// statement as of its start (PostgreSQL at `READ COMMITTED`) the deciding
/// statement starts after the other batch committed and sees its outcome:
/// a drop that went first leaves the swap counting missing pieces, and a
/// swap that went first leaves the drop seeing the row name its version.
///
/// # Returns
///
/// `None` when there is no version to lock.
fn lock_versions(work_id: &str, versions: &[&str]) -> Option<TypedDbStatement> {
    if versions.is_empty() {
        return None;
    }
    let mut binds = vec![batch::text(work_id)];
    binds.extend(versions.iter().map(|version| batch::text(version)));
    let marks = vec!["?"; versions.len()].join(", ");
    Some(batch::exec(
        &format!(
            "UPDATE work_text_parts SET body = body \
             WHERE work_id = ? AND version IN ({marks})"
        ),
        binds,
    ))
}

/// The texts one version's `pieces` join into, or `None` when a text's
/// pieces are not a gapless run of its piece count from 0.
fn joined(pieces: &[work_text_parts::Model]) -> Option<BTreeMap<TextField, String>> {
    let mut by_field: BTreeMap<TextField, Vec<&work_text_parts::Model>> = BTreeMap::new();
    for piece in pieces {
        by_field
            .entry(TextField::parse(&piece.field)?)
            .or_default()
            .push(piece);
    }
    let mut out = BTreeMap::new();
    for (field, mut run) in by_field {
        run.sort_by_key(|piece| piece.seq);
        let count = run.first().map(|piece| piece.parts)?;
        let gapless = i64::try_from(run.len()).ok() == Some(count)
            && (0_i64..)
                .zip(&run)
                .all(|(seq, piece)| piece.seq == seq && piece.parts == count);
        if !gapless {
            return None;
        }
        out.insert(
            field,
            run.into_iter().map(|piece| piece.body.as_str()).collect(),
        );
    }
    Some(out)
}
