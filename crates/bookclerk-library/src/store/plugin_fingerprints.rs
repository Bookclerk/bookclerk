//! The stored audio fingerprints plugins read through `env.LIBRARY`
//! (`docs/adr/plugin-library-bindings.md`,
//! `docs/adr/audio-fingerprints.md`).
//!
//! A copy is listed only while every one of its audio files has a print of
//! the bytes now at its key, so a plugin never takes part of a book for the
//! whole of it. The answer names no destination, file or holder.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bookclerk_plugin_abi::library::CheckedPage;
use bookclerk_plugin_abi::{
    AudioFingerprint, FingerprintPage, FingerprintedCopy, Identifier, PluginError,
    MAX_FINGERPRINT_FILES,
};
use bookclerk_resolve::IdentifierScheme;
use sea_orm::sea_query::{Expr, ExprTrait as _, Query, SelectStatement};
use sea_orm::{
    ColumnTrait as _, EntityTrait as _, QueryFilter as _, QueryOrder as _, QuerySelect as _,
};

use super::edition_files::{
    other_language_files, sort_audio_files, FileOwner, FileRole, ProbedAudioFile,
};
use super::file_fingerprints::FIRST_STREAM;
use super::library_model::find_chunked_paged;
use super::patron_activity::refusal;
use super::patron_activity_lists::Position;
use super::wanted_titles::wire_scheme;
use super::LibraryStore;
use crate::column_read::SelectColumnExt as _;
use crate::entities::{
    edition_file_fingerprint_segments as segments, edition_file_fingerprints as prints,
    edition_files, edition_identifiers, editions,
};
use crate::error::{LibraryError, Result};

/// Editions whose files are read together. A page stops between two such
/// reads once it is full, so one page never reads a whole library.
const EDITIONS_AT_ONCE: usize = 8;

/// Segments read in one statement: a pair fits the smallest inline reply a
/// database plugin gives (128 KiB).
const SEGMENTS_AT_ONCE: u32 = 2;

/// The file key a print and its file row share.
pub(super) type FileKey = (String, String);

/// A run of one stored print's segments
/// ([`LibraryStore::fingerprint_segments`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintSegments {
    /// How the print was made.
    pub algorithm: String,
    /// Number of hashes in the whole print.
    pub hashes: u64,
    /// The encoded segments asked for, in order; fewer where the print ends.
    pub segments: Vec<Vec<u8>>,
}

/// The audio files that have a print of the bytes now at their key, as the
/// inside of an `EXISTS` in a read of the editions.
fn printed_files() -> SelectStatement {
    let file = |column| Expr::col((edition_files::Entity, column));
    Query::select()
        .expr(Expr::val(1))
        .from(edition_files::Entity)
        .inner_join(
            prints::Entity,
            file(edition_files::Column::Destination)
                .equals((prints::Entity, prints::Column::Destination))
                .and(
                    file(edition_files::Column::StorageKey)
                        .equals((prints::Entity, prints::Column::StorageKey)),
                )
                .and(
                    file(edition_files::Column::WrittenAt)
                        .equals((prints::Entity, prints::Column::WrittenAt)),
                ),
        )
        .and_where(Expr::col((prints::Entity, prints::Column::StreamIndex)).eq(FIRST_STREAM))
        .and_where(Expr::col((prints::Entity, prints::Column::Status)).eq("ok"))
        .and_where(file(edition_files::Column::OwnerKind).eq("edition"))
        .and_where(
            file(edition_files::Column::OwnerId).equals((editions::Entity, editions::Column::Id)),
        )
        .to_owned()
}

/// The file row whose bytes a print is of, as the inside of an `EXISTS` in a
/// read of the prints.
fn file_of_print() -> SelectStatement {
    let mut file = Query::select();
    file.expr(Expr::val(1)).from(edition_files::Entity);
    for (of_file, of_print) in [
        (
            edition_files::Column::Destination,
            prints::Column::Destination,
        ),
        (
            edition_files::Column::StorageKey,
            prints::Column::StorageKey,
        ),
        (edition_files::Column::WrittenAt, prints::Column::WrittenAt),
    ] {
        file.and_where(
            Expr::col((edition_files::Entity, of_file)).equals((prints::Entity, of_print)),
        );
    }
    file
}

/// The current prints of whole streams, whichever file they are of.
fn current_prints(file: SelectStatement) -> sea_orm::Select<prints::Entity> {
    prints::Entity::find()
        .filter(prints::Column::StreamIndex.eq(FIRST_STREAM))
        .filter(prints::Column::Status.eq("ok"))
        .filter(Expr::exists(file))
}

/// A stored print as plugins see it; `None` for a count no print reaches.
fn audio_fingerprint(row: &prints::Model) -> Option<AudioFingerprint> {
    Some(AudioFingerprint {
        algorithm: row.algorithm.clone(),
        digest: row.digest.clone(),
        hashes: u32::try_from(row.hashes)
            .ok()
            .filter(|hashes| *hashes > 0)?,
        duration_ms: u64::try_from(row.duration_ms).ok()?,
    })
}

/// A copy's prints in playing order, and the store it came from.
type CopyPrints = (Vec<AudioFingerprint>, Option<String>);

/// The copies of one edition whose every audio file has a print, each set of
/// prints once, in an order that depends on the prints alone.
///
/// Files another language's recording of a copy was written to are no part of
/// it ([`other_language_files`]). Files recorded together with two primary
/// audio files are not one copy, and are left out.
///
/// # Arguments
///
/// * `files` - The edition's audio files, with the store each came from.
/// * `prints` - The current prints, by file.
fn copies_of(
    files: Vec<(ProbedAudioFile, Option<String>)>,
    prints: &HashMap<FileKey, AudioFingerprint>,
) -> Vec<CopyPrints> {
    let stores: HashMap<FileKey, Option<String>> = files
        .iter()
        .map(|(file, store)| {
            let key = (file.destination.clone(), file.storage_key.clone());
            (key, store.clone())
        })
        .collect();
    let files: Vec<ProbedAudioFile> = files.into_iter().map(|(file, _)| file).collect();
    let foreign = other_language_files(&files);
    let mut groups: BTreeMap<(&str, Option<String>), Vec<&ProbedAudioFile>> = BTreeMap::new();
    for file in &files {
        if !foreign.contains(&(file.destination.clone(), file.storage_key.clone())) {
            let copy = file.copy.as_ref().map(ToString::to_string);
            groups
                .entry((file.destination.as_str(), copy))
                .or_default()
                .push(file);
        }
    }
    let mut copies: BTreeMap<Vec<String>, CopyPrints> = BTreeMap::new();
    for mut group in groups.into_values() {
        let primaries = group.iter().filter(|file| file.role == FileRole::Audio);
        let most = usize::try_from(MAX_FINGERPRINT_FILES).unwrap_or(usize::MAX);
        if primaries.count() > 1 || group.len() > most {
            continue;
        }
        sort_audio_files(&mut group);
        let keys: Vec<FileKey> = group
            .iter()
            .map(|file| (file.destination.clone(), file.storage_key.clone()))
            .collect();
        let Some(found) = keys
            .iter()
            .map(|key| prints.get(key).cloned())
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        // The store is the copy's only when all its files name the same one.
        let named: BTreeSet<Option<&String>> = keys
            .iter()
            .map(|key| stores.get(key).and_then(Option::as_ref))
            .collect();
        let store = named
            .first()
            .filter(|_| named.len() == 1)
            .and_then(|store| store.cloned());
        let digests = found.iter().map(|print| print.digest.clone()).collect();
        let entry = copies.entry(digests).or_insert((found, None));
        // The same sound may stand in two places, one of which knows more.
        entry.1 = entry.1.take().or(store);
    }
    copies.into_values().collect()
}

impl LibraryStore {
    /// One page of the stored copies whose every audio file has a
    /// fingerprint, by edition id.
    ///
    /// The caller has checked that the operator approved reading them. A
    /// page ends early once it names [`MAX_FINGERPRINT_FILES`] files.
    ///
    /// # Arguments
    ///
    /// * `page` - The checked cursor and limit.
    ///
    /// # Errors
    ///
    /// `invalid_cursor` for a cursor this did not answer, and `unavailable`
    /// when the library cannot be read.
    pub async fn plugin_fingerprints(
        &self,
        page: CheckedPage<'_>,
    ) -> std::result::Result<FingerprintPage, PluginError> {
        let from = Position::parse(page.cursor, 1)?;
        self.fingerprints_from(&from, page.limit)
            .await
            .map_err(refusal)
    }

    /// [`Self::plugin_fingerprints`] from a position: the last edition the
    /// page before read, and how many of its copies it gave out.
    async fn fingerprints_from(&self, from: &Position, limit: u32) -> Result<FingerprintPage> {
        let mut select = editions::Entity::find().filter(Expr::exists(printed_files()));
        if let Some(edition) = from.first_key() {
            select = select.filter(editions::Column::Id.gte(edition));
        }
        // One more edition than copies asked for tells whether more follow.
        // At least two are read, so a walk always gets past the edition its
        // cursor names.
        let take = u64::from(limit).saturating_add(1);
        let take = Ord::max(Ord::min(take, super::keyset::result_page(self)), 2);
        let listed: Vec<String> = select
            .order_by_asc(editions::Column::Id)
            .limit(take)
            .into_column::<String, _>(editions::Column::Id)
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        let more = u64::try_from(listed.len()).is_ok_and(|read| read == take);
        let most_copies = usize::try_from(limit).unwrap_or(usize::MAX);
        let most_files = usize::try_from(MAX_FINGERPRINT_FILES).unwrap_or(usize::MAX);
        let mut copies: Vec<FingerprintedCopy> = Vec::new();
        let mut files = 0_usize;
        // Where the page after goes on, once an edition was read.
        let mut reached: Option<(&String, u64)> = None;
        for part in listed.chunks(EDITIONS_AT_ONCE) {
            let mut found = self.fingerprinted_copies(part).await?;
            for edition in part {
                let mut given = if from.first_key() == Some(edition.as_str()) {
                    from.seen()
                } else {
                    0
                };
                let skip = usize::try_from(given).unwrap_or(usize::MAX);
                for copy in found
                    .remove(edition)
                    .unwrap_or_default()
                    .into_iter()
                    .skip(skip)
                {
                    let over = files.saturating_add(copy.files.len()) > most_files;
                    if copies.len() == most_copies || (over && !copies.is_empty()) {
                        let at = if given > 0 {
                            Some(Position::at(vec![edition.clone()], given))
                        } else {
                            reached.map(|(id, given)| Position::at(vec![id.clone()], given))
                        };
                        return Ok(FingerprintPage {
                            copies,
                            cursor: at.as_ref().map(Position::encode),
                        });
                    }
                    files += copy.files.len();
                    given = given.saturating_add(1);
                    copies.push(copy);
                }
                // An edition with no copy to list still counts as read.
                reached = Some((edition, Ord::max(given, 1)));
            }
        }
        Ok(FingerprintPage {
            copies,
            cursor: reached
                .filter(|_| more)
                .map(|(id, given)| Position::at(vec![id.clone()], given).encode()),
        })
    }

    /// The audio files of `edition_ids`: whole books, parts and chapters.
    pub(super) async fn audio_files_of(
        &self,
        edition_ids: &[String],
    ) -> Result<Vec<edition_files::Model>> {
        find_chunked_paged::<edition_files::Entity, _>(
            self,
            edition_ids,
            &[
                edition_files::Column::Destination,
                edition_files::Column::StorageKey,
            ],
            |part| {
                edition_files::Entity::find()
                    .filter(edition_files::Column::OwnerKind.eq("edition"))
                    .filter(edition_files::Column::OwnerId.is_in(part.iter().cloned()))
                    .filter(edition_files::Column::Role.is_in([
                        FileRole::Audio.as_str(),
                        FileRole::Part.as_str(),
                        FileRole::Chapter.as_str(),
                    ]))
            },
        )
        .await
    }

    /// The print of the bytes now at each audio file of `edition_ids` that
    /// has one, by file, with the `written_at` of the bytes it was made of:
    /// a file read before may have been replaced since.
    pub(super) async fn current_prints_of(
        &self,
        edition_ids: &[String],
    ) -> Result<HashMap<FileKey, (String, AudioFingerprint)>> {
        Ok(find_chunked_paged::<prints::Entity, _>(
            self,
            edition_ids,
            &[prints::Column::Destination, prints::Column::StorageKey],
            |part| {
                let mut file = file_of_print();
                file.and_where(edition_files::Column::OwnerKind.eq("edition"))
                    .and_where(edition_files::Column::OwnerId.is_in(part.iter().cloned()));
                current_prints(file)
            },
        )
        .await?
        .into_iter()
        .filter_map(|row| {
            let print = audio_fingerprint(&row)?;
            Some((
                (row.destination, row.storage_key),
                (row.written_at, print),
            ))
        })
        .collect())
    }

    /// The copies of `edition_ids` a plugin may list, by edition.
    async fn fingerprinted_copies(
        &self,
        edition_ids: &[String],
    ) -> Result<HashMap<String, Vec<FingerprintedCopy>>> {
        let rows = self.audio_files_of(edition_ids).await?;
        let current: HashMap<FileKey, AudioFingerprint> = self
            .current_prints_of(edition_ids)
            .await?
            .into_iter()
            .map(|(file, (_, print))| (file, print))
            .collect();
        let mut identifiers = self.wire_identifiers_of(edition_ids).await?;
        let given = self
            .product_identifiers_of(edition_ids, &identifiers)
            .await?;
        let works = self
            .works_of_editions(edition_ids.iter().cloned().collect())
            .await?;
        let mut files: HashMap<String, Vec<(ProbedAudioFile, Option<String>)>> = HashMap::new();
        for row in rows {
            // A file of no library copy may be an upload, whatever store an
            // earlier probe guessed for it.
            let store = row
                .source_store
                .clone()
                .filter(|_| row.copy_format.is_some());
            if let Some(FileOwner::Edition(edition)) =
                FileOwner::from_row(&row.owner_kind, row.owner_id.clone())
            {
                files
                    .entry(edition)
                    .or_default()
                    .push((ProbedAudioFile::without_streams(row), store));
            }
        }
        Ok(files
            .into_iter()
            .map(|(edition, files)| {
                let named = identifiers.remove(&edition).unwrap_or_default();
                let copies = copies_of(files, &current)
                    .into_iter()
                    .map(|(files, store)| FingerprintedCopy {
                        work_id: works.get(&edition).cloned(),
                        edition_id: edition.clone(),
                        identifiers: named.clone(),
                        // What a store gave says nothing of an upload, nor
                        // of a copy from another store.
                        store_identifiers: store
                            .as_ref()
                            .and_then(|store| given.get(&(edition.clone(), store.clone())))
                            .cloned()
                            .unwrap_or_default(),
                        store,
                        files,
                    })
                    .collect();
                (edition, copies)
            })
            .collect())
    }

    /// Each edition's own identifiers as plugins name them, in the order of
    /// their schemes and values. A stored scheme this build does not know is
    /// left out, and so is an identifier only outside word gave: a plugin
    /// passes these on as the library's.
    pub(super) async fn wire_identifiers_of(
        &self,
        edition_ids: &[String],
    ) -> Result<HashMap<String, Vec<Identifier>>> {
        use edition_identifiers::Column as C;
        let rows = find_chunked_paged::<edition_identifiers::Entity, _>(
            self,
            edition_ids,
            &[C::EditionId, C::Scheme, C::Value, C::Marketplace],
            |part| {
                edition_identifiers::Entity::find()
                    .filter(C::EditionId.is_in(part.iter().cloned()))
                    .filter(C::Vouched.ne(0))
            },
        )
        .await?;
        let mut named: HashMap<String, Vec<Identifier>> = HashMap::new();
        for row in rows {
            let Some(scheme) = IdentifierScheme::parse(&row.scheme) else {
                continue;
            };
            named.entry(row.edition_id).or_default().push(Identifier {
                scheme: wire_scheme(scheme),
                value: row.value,
                marketplace: Some(row.marketplace).filter(|market| !market.is_empty()),
            });
        }
        Ok(named)
    }

    /// A run of the segments of a stored print named by its digest.
    ///
    /// Any file's print will do: prints with one digest hold the same
    /// hashes. The segments are read over several statements, and the row is
    /// read again after them, so a print replaced meanwhile answers nothing.
    ///
    /// # Arguments
    ///
    /// * `digest` - Lowercase hex SHA-256 of the print.
    /// * `first` - The first segment to read, from 0.
    /// * `count` - Most segments to read.
    ///
    /// # Returns
    ///
    /// `None` when no file now stored has that print.
    ///
    /// # Errors
    ///
    /// Returns the error of a failed read.
    pub async fn fingerprint_segments(
        &self,
        digest: &str,
        first: u32,
        count: u32,
    ) -> Result<Option<PrintSegments>> {
        let current = || current_prints(file_of_print()).filter(prints::Column::Digest.eq(digest));
        let Some(row) = current()
            .order_by_asc(prints::Column::Destination)
            .order_by_asc(prints::Column::StorageKey)
            .limit(1)
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let Ok(hashes) = u64::try_from(row.hashes) else {
            return Ok(None);
        };
        let asked = i64::from(first).saturating_add(i64::from(count));
        let end = Ord::min(asked, row.segments);
        let mut read: Vec<Vec<u8>> = Vec::new();
        let mut next = i64::from(first);
        while next < end {
            let stop = Ord::min(next.saturating_add(i64::from(SEGMENTS_AT_ONCE)), end);
            let page = segments::Entity::find()
                .filter(segments::Column::Destination.eq(row.destination.as_str()))
                .filter(segments::Column::StorageKey.eq(row.storage_key.as_str()))
                .filter(segments::Column::StreamIndex.eq(FIRST_STREAM))
                .filter(segments::Column::Seq.gte(next))
                .filter(segments::Column::Seq.lt(stop))
                .order_by_asc(segments::Column::Seq)
                .all(self.db())
                .await
                .map_err(LibraryError::Orm)?;
            for segment in page {
                if segment.seq != next {
                    return Ok(None);
                }
                read.push(segment.data);
                next += 1;
            }
            if next != stop {
                return Ok(None);
            }
        }
        let still = current()
            .filter(prints::Column::Destination.eq(row.destination.as_str()))
            .filter(prints::Column::StorageKey.eq(row.storage_key.as_str()))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        if still.as_ref() != Some(&row) {
            return Ok(None);
        }
        Ok(Some(PrintSegments {
            algorithm: row.algorithm,
            hashes,
            segments: read,
        }))
    }
}
