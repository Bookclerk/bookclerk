//! Text vectors in the `embeddings` table: the one durable copy.
//!
//! A vector belongs to a [`VectorSpace`]: the model that made it and that
//! model's revision. Vectors are compared only inside one space, so every
//! read here names the space it wants. Five kinds of target are stored:
//! works ([`VECTOR_KIND_WORK`], keyed by `works.id`), the plot summaries
//! of works ([`VECTOR_KIND_NARRATIVE`], also keyed by `works.id`, folded
//! into the work's vector), plain texts ([`VECTOR_KIND_TEXT`], keyed by
//! the SHA-256 of the text, so every candidate with the same text shares
//! one vector), and what a stored transcript says: the book
//! ([`VECTOR_KIND_TRANSCRIPT`], keyed by `editions.id`) and each
//! two-minute window of it ([`VECTOR_KIND_SECTION`], keyed by
//! [`section_target`]).
//!
//! See `docs/adr/ai-models.md`, *Vectors are stored once and searched in
//! memory*, and `docs/internals/discovery.md`, *Embeddings*.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sea_orm::sea_query::{Expr, OnConflict, Query};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set};

use bookclerk_plugin_abi::TypedDbStatement;

use super::library_model::find_chunked;
use super::taste_inputs::{taste_input_bump, TasteInputKey};
use super::transcripts::standing_writes;
use super::write_batches::WriteBatches;
use super::{now_str, LibraryStore};
use crate::entities::{embeddings, works};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;

/// `embeddings.target_kind` of a work's vector; the target id is `works.id`.
pub const VECTOR_KIND_WORK: &str = "work";

/// `embeddings.target_kind` of the vector of a work's plot summary, which
/// a metadata provider's `passages` answered; the target id is `works.id`
/// and the text hash names the passage's language and revision (the text
/// itself lives in `work_passages`). The work's own vector folds it in.
pub const VECTOR_KIND_NARRATIVE: &str = "narrative";

/// `embeddings.target_kind` of a plain text's vector; the target id is the
/// SHA-256 hex of the text.
pub const VECTOR_KIND_TEXT: &str = "text";

/// `embeddings.target_kind` of the vector of what an edition's stored
/// transcript says: its windows' vectors as one. The target id is
/// `editions.id` and the text hash is the transcript's write id
/// (`edition_file_transcripts.write_id`), so a transcript made again has
/// no vector until it is embedded again (`docs/adr/transcripts.md`).
pub const VECTOR_KIND_TRANSCRIPT: &str = "transcript";

/// `embeddings.target_kind` of the vector of one two-minute window of an
/// edition's stored transcript. The target id is [`section_target`] and
/// the text hash is the transcript's write id.
pub const VECTOR_KIND_SECTION: &str = "section";

/// The target id of the [`VECTOR_KIND_SECTION`] vector of the window
/// that starts `start_ms` milliseconds into the copy's running time, in
/// the transcript of `edition_id` that `write_id` stored.
///
/// The write is part of the id, so the windows of a transcript made
/// again never take the place of those of the one before: two nodes
/// embedding two writes of one edition at once each store their own.
#[must_use]
pub fn section_target(edition_id: &str, write_id: &str, start_ms: u64) -> String {
    format!("{edition_id}:{write_id}:{start_ms}")
}

/// What made a set of vectors. Vectors of two different spaces are never
/// compared.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VectorSpace {
    /// What made the vectors: `@<plugin id>/<model id>` for a model a
    /// plugin serves, or the stand-in's own id.
    pub model: String,
    /// The model's digest of everything that decides its output (weights,
    /// tokenizer, language packs); empty for the stand-in.
    pub revision: String,
    /// BCP 47 tags of the languages the model was loaded for, joined by
    /// `,`. Recorded beside the vectors; the revision already covers it,
    /// so it takes no part in comparing two spaces.
    pub packs: String,
}

impl VectorSpace {
    /// Whether `other` is this space: the same model at the same revision.
    #[must_use]
    pub fn same_as(&self, other: &Self) -> bool {
        self.model == other.model && self.revision == other.revision
    }
}

/// How many work vectors one space holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceCoverage {
    /// The space.
    pub space: VectorSpace,
    /// Work vectors stored in it.
    pub works: u64,
    /// When the newest of them was written.
    pub newest: Option<DateTime<Utc>>,
}

/// One vector to store.
#[derive(Debug, Clone, Copy)]
pub struct NewVector<'a> {
    /// Id of the target within its kind.
    pub target_id: &'a str,
    /// The vector as little-endian `f32`s.
    pub vector: &'a [u8],
    /// SHA-256 hex of the text that was embedded.
    pub text_hash: &'a str,
}

/// A stored vector with what it was made from.
#[derive(Debug, Clone, PartialEq)]
pub struct StampedVector {
    /// The vector as little-endian `f32`s.
    pub vector: Vec<u8>,
    /// What is stored beside it to say what it was made from (the text
    /// hash column).
    pub stamp: String,
}

/// The rows of `space`.
fn in_space(space: &VectorSpace) -> sea_orm::Condition {
    sea_orm::Condition::all()
        .add(embeddings::Column::Model.eq(space.model.as_str()))
        .add(embeddings::Column::Revision.eq(space.revision.as_str()))
}

impl LibraryStore {
    /// Stores vectors of one kind in one space, replacing the vector a
    /// target already has there.
    ///
    /// The rows go out in as few atomic batches as the database plugin's
    /// limits allow, each with the change to the taste inputs that work
    /// vectors make ([`TasteInputKey::Catalog`]): a taste built from the
    /// earlier vectors reads as stale as soon as the new ones are stored.
    /// Those of transcripts move a counter of their own the same way
    /// ([`Self::transcript_vector_coverage`]).
    ///
    /// # Arguments
    ///
    /// * `target_kind` - [`VECTOR_KIND_WORK`], [`VECTOR_KIND_NARRATIVE`],
    ///   [`VECTOR_KIND_TEXT`], [`VECTOR_KIND_TRANSCRIPT`] or
    ///   [`VECTOR_KIND_SECTION`].
    /// * `space` - The space the vectors belong to.
    /// * `dims` - Numbers in each vector.
    /// * `vectors` - The vectors.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a write fails or a vector is larger
    /// than one request may carry; the vectors in the batches before it are
    /// stored.
    pub async fn put_vectors(
        &self,
        target_kind: &str,
        space: &VectorSpace,
        dims: i64,
        vectors: &[NewVector<'_>],
    ) -> Result<()> {
        let caps = self.db_capabilities();
        let mut batches = WriteBatches::new(caps, "vector").folding_repeats(caps);
        let counted = match target_kind {
            VECTOR_KIND_WORK => Some(TasteInputKey::Catalog),
            // A reader misses no vector that took the place of another,
            // whatever the writer's clock says.
            VECTOR_KIND_TRANSCRIPT => Some(TasteInputKey::Transcripts),
            _ => None,
        };
        for bump in counted.into_iter().flat_map(taste_input_bump) {
            batches = batches.with_trailer(bump)?;
        }
        for new in vectors {
            let now = now_str();
            let row = embeddings::ActiveModel {
                id: sea_orm::NotSet,
                target_kind: Set(target_kind.to_string()),
                target_id: Set(new.target_id.to_string()),
                model: Set(space.model.clone()),
                revision: Set(space.revision.clone()),
                packs: Set(space.packs.clone()),
                dims: Set(dims),
                vector: Set(new.vector.to_vec()),
                text_hash: Set(new.text_hash.to_string()),
                created_at: Set(now.clone()),
                updated_at: Set(now),
            };
            let insert = embeddings::Entity::insert(row).on_conflict(
                OnConflict::columns([
                    embeddings::Column::TargetKind,
                    embeddings::Column::TargetId,
                    embeddings::Column::Model,
                    embeddings::Column::Revision,
                ])
                .update_columns([
                    embeddings::Column::Packs,
                    embeddings::Column::Dims,
                    embeddings::Column::Vector,
                    embeddings::Column::TextHash,
                    embeddings::Column::UpdatedAt,
                ])
                .to_owned(),
            );
            if let Some(full) = batches.push(crate::store_support::sea_exec(&insert)?)? {
                self.put_vector_batch(full).await?;
            }
        }
        if let Some(last) = batches.finish() {
            self.put_vector_batch(last).await?;
        }
        Ok(())
    }

    /// Sends one batch of [`Self::put_vectors`].
    ///
    /// # Errors
    ///
    /// Returns the database error; nothing in the batch is stored then.
    async fn put_vector_batch(&self, statements: Vec<TypedDbStatement>) -> Result<()> {
        let operation_id = format!("vectors-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// Stored text hashes of targets in one space, keyed by target id.
    /// Targets with no vector there are absent.
    ///
    /// Reads in chunks sized from the adapter's limits, so one call
    /// replaces a lookup per target.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn vector_text_hashes(
        &self,
        target_kind: &str,
        space: &VectorSpace,
        target_ids: &[String],
    ) -> Result<HashMap<String, String>> {
        /// One stored hash, decoded by column name: the host database proxy
        /// does not keep the select order, so a positional tuple read could
        /// swap the columns.
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct StoredHash {
            /// `embeddings.target_id`.
            target_id: String,
            /// `embeddings.text_hash`.
            text_hash: String,
        }
        let mut hashes = HashMap::with_capacity(target_ids.len());
        let query = |chunk: &[String]| {
            embeddings::Entity::find()
                .select_only()
                .column(embeddings::Column::TargetId)
                .column(embeddings::Column::TextHash)
                .filter(embeddings::Column::TargetKind.eq(target_kind))
                .filter(in_space(space))
                .filter(embeddings::Column::TargetId.is_in(chunk.iter().cloned()))
        };
        // One row per target in a space: a chunk no wider than one reply's
        // rows fits it, and each statement is narrowed until the backend's
        // binds and statement size admit it.
        let width = self
            .wide_lookup_chunk()
            .min(usize::try_from(super::keyset::result_page(self)).unwrap_or(usize::MAX));
        let fits = |part: &[String]| {
            crate::store_support::sea_exec(&query(part))
                .map_or(true, |stmt| self.admits_read(&stmt))
        };
        for chunk in super::holdings::fitting_chunks(target_ids, width, fits) {
            let rows = query(chunk)
                .into_model::<StoredHash>()
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            hashes.extend(rows.into_iter().map(|row| (row.target_id, row.text_hash)));
        }
        Ok(hashes)
    }

    /// Stored vectors of targets in one space, keyed by target id, as
    /// little-endian `f32` bytes. Targets with no vector there are absent.
    ///
    /// Reads in chunks that narrow until each reply fits the adapter's
    /// limits, so a space of long vectors is still read.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn vectors(
        &self,
        target_kind: &str,
        space: &VectorSpace,
        target_ids: &[String],
    ) -> Result<HashMap<String, Vec<u8>>> {
        let rows = find_chunked(self, target_ids, |part| {
            embeddings::Entity::find()
                .filter(embeddings::Column::TargetKind.eq(target_kind))
                .filter(in_space(space))
                .filter(embeddings::Column::TargetId.is_in(part.iter().cloned()))
        })
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| (row.target_id, row.vector))
            .collect())
    }

    /// [`Self::vectors`] with the stamp stored beside each vector.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn stamped_vectors(
        &self,
        target_kind: &str,
        space: &VectorSpace,
        target_ids: &[String],
    ) -> Result<HashMap<String, StampedVector>> {
        let rows = find_chunked(self, target_ids, |part| {
            embeddings::Entity::find()
                .filter(embeddings::Column::TargetKind.eq(target_kind))
                .filter(in_space(space))
                .filter(embeddings::Column::TargetId.is_in(part.iter().cloned()))
        })
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    row.target_id,
                    StampedVector {
                        vector: row.vector,
                        stamp: row.text_hash,
                    },
                )
            })
            .collect())
    }

    /// Every work vector of one space, as `(work id, little-endian `f32`
    /// bytes)` in work id order.
    ///
    /// Read in keyset pages that narrow until each reply fits the
    /// adapter's limits. The whole space is returned at once: a node's
    /// search index holds it in memory anyway.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn work_vectors_in(&self, space: &VectorSpace) -> Result<Vec<(String, Vec<u8>)>> {
        let rows = super::keyset::read_keyset(
            self,
            embeddings::Entity::find()
                .filter(embeddings::Column::TargetKind.eq(VECTOR_KIND_WORK))
                .filter(in_space(space)),
            &[embeddings::Column::TargetId],
        )
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| (row.target_id, row.vector))
            .collect())
    }

    /// What is said in each top-level work's recordings, as the vectors of
    /// its editions' standing transcripts in one space.
    ///
    /// # Returns
    ///
    /// `(work id, little-endian f32 bytes)` for each transcript with a
    /// vector there, in edition id order: a work with several transcribed
    /// editions, or a show with several episodes, is named for each.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn transcript_vectors_in(
        &self,
        space: &VectorSpace,
    ) -> Result<Vec<(String, Vec<u8>)>> {
        let rows = super::keyset::read_keyset(
            self,
            embeddings::Entity::find()
                .filter(embeddings::Column::TargetKind.eq(VECTOR_KIND_TRANSCRIPT))
                .filter(in_space(space))
                .filter(embeddings::Column::TextHash.in_subquery(standing_writes())),
            &[embeddings::Column::TargetId],
        )
        .await?;
        let work_of = self
            .works_of_editions(rows.iter().map(|row| row.target_id.clone()).collect())
            .await?;
        let mut work_ids: Vec<String> = work_of.values().cloned().collect();
        work_ids.sort();
        work_ids.dedup();
        // An episode's words are its show's.
        let show_of: HashMap<String, String> = find_chunked(self, &work_ids, |part| {
            works::Entity::find()
                .filter(works::Column::Id.is_in(part.iter().cloned()))
                .filter(works::Column::ParentWorkId.is_not_null())
        })
        .await?
        .into_iter()
        .filter_map(|work| Some((work.id, work.parent_work_id?)))
        .collect();
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let work = work_of.get(&row.target_id)?;
                let work = show_of.get(work).unwrap_or(work);
                Some((work.clone(), row.vector))
            })
            .collect())
    }

    /// How many vectors of standing transcripts one space holds, and how
    /// many times a transcript's vector was stored in any space: when either
    /// changed, a reader of [`Self::transcript_vectors_in`] reads again. The
    /// second is a counter, not a time, so nodes whose clocks differ do not
    /// hide a vector from each other.
    ///
    /// Read it before the vectors, so a write between the two is seen the
    /// next time.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn transcript_vector_coverage(
        &self,
        space: &VectorSpace,
    ) -> Result<(u64, i64)> {
        /// The count, decoded by column name.
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct Coverage {
            /// Vectors of standing transcripts in the space.
            n: i64,
        }
        let stored = self.taste_input_revision(TasteInputKey::Transcripts).await?;
        let coverage = embeddings::Entity::find()
            .select_only()
            .column_as(embeddings::Column::Id.count(), "n")
            .filter(embeddings::Column::TargetKind.eq(VECTOR_KIND_TRANSCRIPT))
            .filter(in_space(space))
            .filter(embeddings::Column::TextHash.in_subquery(standing_writes()))
            .into_model::<Coverage>()
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let held = coverage.map_or(0, |coverage| u64::try_from(coverage.n).unwrap_or(0));
        Ok((held, stored))
    }

    /// The spaces that hold work vectors, with how many each holds.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn work_vector_spaces(&self) -> Result<Vec<SpaceCoverage>> {
        /// One space's group, decoded by column name (the host database
        /// proxy does not keep the select order).
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct Group {
            /// `embeddings.model`.
            model: String,
            /// `embeddings.revision`.
            revision: String,
            /// The group's newest `embeddings.packs`.
            packs: Option<String>,
            /// Work vectors in the group.
            n: i64,
            /// The group's newest `embeddings.updated_at`.
            newest: Option<String>,
        }
        // The groups are read in pages of at most one reply's rows, each
        // starting after the last space of the one before.
        let key = [embeddings::Column::Model, embeddings::Column::Revision];
        let page = super::keyset::result_page(self);
        let mut rows: Vec<Group> = Vec::new();
        loop {
            let mut query = embeddings::Entity::find()
                .select_only()
                .column(embeddings::Column::Model)
                .column(embeddings::Column::Revision)
                .column_as(embeddings::Column::Packs.max(), "packs")
                .column_as(embeddings::Column::Id.count(), "n")
                .column_as(embeddings::Column::UpdatedAt.max(), "newest")
                .filter(embeddings::Column::TargetKind.eq(VECTOR_KIND_WORK));
            if let Some(last) = rows.last() {
                query = query.filter(super::keyset::after_key(
                    &key,
                    &[last.model.clone().into(), last.revision.clone().into()],
                ));
            }
            let groups = query
                .group_by(embeddings::Column::Model)
                .group_by(embeddings::Column::Revision)
                .order_by_asc(embeddings::Column::Model)
                .order_by_asc(embeddings::Column::Revision)
                .limit(page)
                .into_model::<Group>()
                .all(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?;
            let full = u64::try_from(groups.len()).unwrap_or(u64::MAX) >= page;
            rows.extend(groups);
            if !full {
                break;
            }
        }
        Ok(rows
            .into_iter()
            .map(|group| SpaceCoverage {
                space: VectorSpace {
                    model: group.model,
                    revision: group.revision,
                    packs: group.packs.unwrap_or_default(),
                },
                works: u64::try_from(group.n).unwrap_or(0),
                newest: group
                    .newest
                    .as_deref()
                    .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
                    .map(|at| at.with_timezone(&Utc)),
            })
            .collect())
    }

    /// How many works the library has.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn count_works(&self) -> Result<u64> {
        /// The count, decoded by column name.
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct Count {
            /// Rows of `works`.
            n: i64,
        }
        let count = works::Entity::find()
            .select_only()
            .column_as(works::Column::Id.count(), "n")
            .into_model::<Count>()
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(count.map_or(0, |count| u64::try_from(count.n).unwrap_or(0)))
    }

    /// Deletes work and narrative vectors (every space) whose work no
    /// longer exists, and answers how many it removed.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the delete fails.
    pub async fn prune_orphan_work_vectors(&self) -> Result<u64> {
        Ok(embeddings::Entity::delete_many()
            .filter(embeddings::Column::TargetKind.is_in([VECTOR_KIND_WORK, VECTOR_KIND_NARRATIVE]))
            .filter(
                embeddings::Column::TargetId.not_in_subquery(
                    Query::select()
                        .column(works::Column::Id)
                        .from(works::Entity)
                        .to_owned(),
                ),
            )
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .rows_affected)
    }

    /// Deletes every vector, of any kind, outside `keep` that was last
    /// written or used before `before`, and answers how many it removed.
    ///
    /// Called once `keep` holds a vector for every work, so the vectors of
    /// a model the library moved away from do not stay. The age limit
    /// leaves alone a space another node is still writing.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the delete fails.
    pub async fn prune_vectors_outside(
        &self,
        keep: &VectorSpace,
        before: DateTime<Utc>,
    ) -> Result<u64> {
        Ok(embeddings::Entity::delete_many()
            .filter(
                sea_orm::Condition::any()
                    .add(embeddings::Column::Model.ne(keep.model.as_str()))
                    .add(embeddings::Column::Revision.ne(keep.revision.as_str())),
            )
            .filter(embeddings::Column::UpdatedAt.lt(before.to_rfc3339()))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .rows_affected)
    }

    /// Deletes the text vectors (every space) last used before `before`,
    /// and answers how many it removed.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the delete fails.
    pub async fn prune_text_vectors(&self, before: DateTime<Utc>) -> Result<u64> {
        Ok(embeddings::Entity::delete_many()
            .filter(embeddings::Column::TargetKind.eq(VECTOR_KIND_TEXT))
            .filter(embeddings::Column::UpdatedAt.lt(before.to_rfc3339()))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .rows_affected)
    }

    /// Marks text vectors of one space as used now, when their last use is
    /// older than `stale`, so [`Self::prune_text_vectors`] keeps what a
    /// ranking still reads without a write per read.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a write fails.
    pub async fn touch_text_vectors(
        &self,
        space: &VectorSpace,
        target_ids: &[String],
        stale: DateTime<Utc>,
    ) -> Result<()> {
        let now = now_str();
        let stale = stale.to_rfc3339();
        let touch = |chunk: &[String]| {
            embeddings::Entity::update_many()
                .col_expr(embeddings::Column::UpdatedAt, Expr::value(now.clone()))
                .filter(embeddings::Column::TargetKind.eq(VECTOR_KIND_TEXT))
                .filter(in_space(space))
                .filter(embeddings::Column::TargetId.is_in(chunk.iter().cloned()))
                .filter(embeddings::Column::UpdatedAt.lt(stale.clone()))
        };
        let fits = |part: &[String]| {
            crate::store_support::sea_exec(&touch(part))
                .map_or(true, |stmt| self.admits_read(&stmt))
        };
        for chunk in super::holdings::fitting_chunks(target_ids, self.wide_lookup_chunk(), fits) {
            touch(chunk)
                .exec(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::DiscoverSubject;
    use crate::test_support::{sqlite, Profile};

    /// Many vectors go out in few batches, a second write replaces them,
    /// and only work vectors make tastes stale.
    #[tokio::test]
    async fn vectors_are_stored_and_replaced_under_every_profile() {
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            let space = VectorSpace {
                model: "@test/model".into(),
                revision: "r1".into(),
                packs: "en".into(),
            };
            let subject = DiscoverSubject::User(1);
            let catalog = || async { store.taste_input_fence(&subject).await.unwrap().catalog };
            let ids: Vec<String> = (0..60).map(|n| format!("w{n:03}")).collect();
            for (round, kind) in [VECTOR_KIND_TEXT, VECTOR_KIND_WORK, VECTOR_KIND_WORK]
                .into_iter()
                .enumerate()
            {
                let vectors: Vec<Vec<u8>> = (0..ids.len())
                    .map(|n| [u8::try_from(n).unwrap(), u8::try_from(round).unwrap()].repeat(64))
                    .collect();
                let hash = format!("h{round}");
                let rows: Vec<NewVector<'_>> = ids
                    .iter()
                    .zip(&vectors)
                    .map(|(id, vector)| NewVector {
                        target_id: id,
                        vector,
                        text_hash: &hash,
                    })
                    .collect();
                let before = catalog().await;
                store.put_vectors(kind, &space, 32, &rows).await.unwrap();
                assert_eq!(
                    catalog().await > before,
                    kind == VECTOR_KIND_WORK,
                    "{name} round {round}"
                );
                let stored = store.vectors(kind, &space, &ids).await.unwrap();
                assert_eq!(stored.len(), ids.len(), "{name} round {round}");
                for (id, vector) in ids.iter().zip(&vectors) {
                    assert_eq!(&stored[id], vector, "{name} {id}");
                }
                let hashes = store.vector_text_hashes(kind, &space, &ids).await.unwrap();
                assert!(hashes.values().all(|stored| *stored == hash), "{name}");
            }
            let before = catalog().await;
            store
                .put_vectors(VECTOR_KIND_WORK, &space, 32, &[])
                .await
                .unwrap();
            assert_eq!(catalog().await, before, "{name}: nothing written");
        }
    }
}
