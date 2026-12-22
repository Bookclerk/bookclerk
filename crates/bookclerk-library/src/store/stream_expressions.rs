//! Which expression each audio stream of an edition's file reads
//! (`edition_file_streams.expression_id`, `docs/adr/audio-streams.md`,
//! decision 2).
//!
//! An edition carries one expression, its primary. A file of the edition
//! can hold streams in other languages, and in the book model a reading
//! in another language is another expression of the work, so each stream
//! links to the expression it reads:
//!
//! - A commentary, a description or another extra reads no expression.
//! - A reading in the primary expression's language, or in none, reads the
//!   primary. When the primary's language is unknown, a reading in the
//!   default stream's language reads it too, since the default stream is
//!   the one the edition was listed as.
//! - A reading in another language reads the work's expression in that
//!   language: the only one of the right kind, else the only one of those
//!   with the primary's abridgement. When none fits, or several fit
//!   equally, the library creates one (the primary's kind for a
//!   dramatisation or a podcast, otherwise a narration; the primary's
//!   abridgement; no credits). Its id is a version 5 UUID over the work,
//!   kind, abridgement and language, so every node and every probe of the
//!   same streams names the same row. A store listing never joins that row,
//!   since the resolver only gives a listing an expression whose credits
//!   match its own, non-empty ones; it stands until something merges it.
//!
//! Titles never decide: the file's own streams and the work they are
//! already filed under are the evidence.

use std::collections::BTreeMap;

use sea_orm::sea_query::{Expr, Query};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use uuid::Uuid;

use super::edition_files::{AudioStream, FileOwner};
use super::keyset::read_keyset;
use super::{now_str, LibraryStore};
use crate::entities::{edition_file_streams, edition_files, editions, expressions};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;

/// Most statements one link batch holds: under the minimum database
/// profile's 40.
const LINKS_PER_BATCH: usize = 30;

/// Where a walk over unlinked streams stands: the last
/// `(destination, storage key, stream index)` it read.
pub type StreamCursor = (String, String, i64);

/// One language an edition's stored files read in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionLanguage {
    /// The normalized language code (`en`, `de`).
    pub language: String,
    /// The expression the streams in it read, when they are linked.
    pub expression_id: Option<String>,
}

/// What one page of [`LibraryStore::link_unlinked_streams`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkedStreams {
    /// Streams that now name their expression.
    pub linked: u64,
    /// The last stream the page read; `None` when the page was empty, so
    /// the walk is done.
    pub last: Option<StreamCursor>,
}

/// Namespace of the version 5 UUIDs of expressions created for a stream's
/// language.
const STREAM_EXPRESSION_NAMESPACE: Uuid =
    Uuid::from_u128(0x9c3e_51a7_2b8d_5f04_b6e1_47d2_0a9f_c358);

/// One stream to link, as [`link_streams`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StreamToLink<'a> {
    /// The stream's normalized language, when the file states one.
    pub language: Option<&'a str>,
    /// Whether the stream reads the book ([`bookclerk_tags::StreamRole::is_reading`]).
    pub reads: bool,
    /// Whether it is the file's default stream.
    pub is_default: bool,
}

/// An expression [`link_streams`] needs that the work does not have yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NewExpression {
    /// Its id, a version 5 UUID over the work, kind, abridgement and
    /// language.
    pub id: String,
    /// The work it realises.
    pub work_id: String,
    /// Its kind (`narration`, `dramatisation` or `original_audio`).
    pub kind: String,
    /// Its language, normalized.
    pub language: String,
    /// The primary expression's abridgement.
    pub abridgement: String,
}

/// What [`link_streams`] decided for a file's streams.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StreamLinks {
    /// The expression each stream reads, in the streams' order; `None` for
    /// an extra.
    pub expression_ids: Vec<Option<String>>,
    /// The expressions to create before the links are written, each once.
    pub new_expressions: Vec<NewExpression>,
}

/// The language a stored expression's code compares as: normalized when
/// the resolver knows it, else trimmed and lower-cased.
fn compared(language: &str) -> String {
    bookclerk_resolve::listing::canonical_language(language)
}

/// The kind of an expression created for another language of `primary`:
/// a dramatisation or a podcast's original audio keeps its kind,
/// anything else (a narration, or a text, translation or graphic an
/// edition rarely carries) is a narration.
fn created_kind(primary: &expressions::Model) -> &'static str {
    match primary.kind.as_str() {
        "dramatisation" => "dramatisation",
        "original_audio" => "original_audio",
        _ => "narration",
    }
}

/// The id of the expression created for `language` of `primary`'s work.
fn created_id(primary: &expressions::Model, kind: &str, language: &str) -> String {
    let name = format!(
        "stream-expression\0{}\0{kind}\0{}\0{language}",
        primary.work_id, primary.abridgement
    );
    Uuid::new_v5(&STREAM_EXPRESSION_NAMESPACE, name.as_bytes()).to_string()
}

/// Links each of a file's streams to the expression it reads.
///
/// # Arguments
///
/// * `primary` - The edition's own expression.
/// * `work_expressions` - Every expression of `primary`'s work (the
///   primary may be among them).
/// * `streams` - The file's streams, in order.
///
/// # Returns
///
/// The expression of each stream and the expressions to create first.
pub(crate) fn link_streams(
    primary: &expressions::Model,
    work_expressions: &[expressions::Model],
    streams: &[StreamToLink<'_>],
) -> StreamLinks {
    let primary_language = primary
        .language
        .as_deref()
        .map(compared)
        .or_else(|| {
            // The stream a player starts on: the first marked default,
            // else the first stream, as `ProbedAudioFile::default_stream`
            // picks it. Its language counts only when it reads the book.
            streams
                .iter()
                .find(|s| s.is_default)
                .or_else(|| streams.first())
                .filter(|s| s.reads)
                .and_then(|s| s.language.map(compared))
        });
    let kind = created_kind(primary);
    let mut by_language: BTreeMap<String, String> = BTreeMap::new();
    let mut links = StreamLinks::default();
    for stream in streams {
        if !stream.reads {
            links.expression_ids.push(None);
            continue;
        }
        let language = stream.language.map(compared);
        let Some(language) = language.filter(|l| primary_language.as_ref() != Some(l)) else {
            links.expression_ids.push(Some(primary.id.clone()));
            continue;
        };
        if let Some(id) = by_language.get(&language) {
            links.expression_ids.push(Some(id.clone()));
            continue;
        }
        let created = created_id(primary, kind, &language);
        let fitting: Vec<&expressions::Model> = work_expressions
            .iter()
            .filter(|x| x.work_id == primary.work_id && x.kind == kind)
            .filter(|x| x.language.as_deref().map(compared).as_ref() == Some(&language))
            .collect();
        let same_abridgement: Vec<&expressions::Model> = fitting
            .iter()
            .copied()
            .filter(|x| x.abridgement == primary.abridgement)
            .collect();
        let id = match (fitting.as_slice(), same_abridgement.as_slice()) {
            ([only], _) | (_, [only]) => only.id.clone(),
            _ => {
                if !fitting.iter().any(|x| x.id == created) {
                    links.new_expressions.push(NewExpression {
                        id: created.clone(),
                        work_id: primary.work_id.clone(),
                        kind: kind.to_owned(),
                        language: language.clone(),
                        abridgement: primary.abridgement.clone(),
                    });
                }
                created
            }
        };
        by_language.insert(language, id.clone());
        links.expression_ids.push(Some(id));
    }
    links
}

/// The languages one edition's reading streams are in, the edition's own
/// first, then the rest in code order; a stream that states none reads in
/// the edition's language.
///
/// # Arguments
///
/// * `own` - The language of the edition's expression, when known.
/// * `streams` - Each reading stream's language and expression.
pub(crate) fn edition_languages<'a>(
    own: Option<&str>,
    streams: impl IntoIterator<Item = (Option<&'a str>, Option<&'a str>)>,
) -> Vec<EditionLanguage> {
    let own = own.map(compared);
    let mut found: BTreeMap<String, Option<String>> = BTreeMap::new();
    for (language, expression_id) in streams {
        let Some(language) = language.map(compared).or_else(|| own.clone()) else {
            continue;
        };
        let entry = found.entry(language).or_default();
        if entry.is_none() {
            *entry = expression_id.map(str::to_owned);
        }
    }
    let mut out: Vec<EditionLanguage> = Vec::with_capacity(found.len());
    if let Some(own) = &own {
        if let Some(expression_id) = found.remove(own) {
            out.push(EditionLanguage {
                language: own.clone(),
                expression_id,
            });
        }
    }
    out.extend(
        found
            .into_iter()
            .map(|(language, expression_id)| EditionLanguage {
                language,
                expression_id,
            }),
    );
    out
}

impl LibraryStore {
    /// The languages the stored audio files of each of `edition_ids` read
    /// in (`edition_languages`), from their current probes. An edition
    /// with no probed stream is left out, so a caller tells "not probed"
    /// from "probed, one language".
    ///
    /// # Arguments
    ///
    /// * `edition_ids` - The editions.
    /// * `own` - Each edition's own language, from its expression.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub async fn edition_stream_languages(
        &self,
        edition_ids: &[String],
        own: &std::collections::HashMap<String, Option<String>>,
    ) -> Result<std::collections::HashMap<String, Vec<EditionLanguage>>> {
        use super::library_model::find_chunked_paged;
        let files = find_chunked_paged::<edition_files::Entity, _>(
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
                    .filter(edition_files::Column::ProbedAt.is_not_null())
            },
        )
        .await?;
        if files.is_empty() {
            return Ok(std::collections::HashMap::new());
        }
        let keys: Vec<String> = files
            .iter()
            .map(|f| f.storage_key.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let rows = find_chunked_paged::<edition_file_streams::Entity, _>(
            self,
            &keys,
            &[
                edition_file_streams::Column::Destination,
                edition_file_streams::Column::StorageKey,
                edition_file_streams::Column::StreamIndex,
            ],
            |part| {
                edition_file_streams::Entity::find()
                    .filter(edition_file_streams::Column::StorageKey.is_in(part.iter().cloned()))
                    .filter(edition_file_streams::Column::Role.is_in([
                        bookclerk_tags::StreamRole::Main.as_str(),
                        bookclerk_tags::StreamRole::Dub.as_str(),
                    ]))
            },
        )
        .await?;
        // A stream counts only while its probe is the file's current one.
        let owner_of: std::collections::HashMap<(&str, &str, &str), &str> = files
            .iter()
            .filter_map(|f| {
                Some((
                    (
                        f.destination.as_str(),
                        f.storage_key.as_str(),
                        f.probed_at.as_deref()?,
                    ),
                    f.owner_id.as_str(),
                ))
            })
            .collect();
        let mut by_edition: std::collections::HashMap<&str, Vec<&edition_file_streams::Model>> =
            std::collections::HashMap::new();
        for row in &rows {
            let key = (
                row.destination.as_str(),
                row.storage_key.as_str(),
                row.probed_at.as_str(),
            );
            if let Some(edition) = owner_of.get(&key) {
                by_edition.entry(edition).or_default().push(row);
            }
        }
        Ok(by_edition
            .into_iter()
            .map(|(edition, streams)| {
                let own_language = own.get(edition).cloned().flatten();
                let languages = edition_languages(
                    own_language.as_deref(),
                    streams
                        .iter()
                        .map(|s| (s.language.as_deref(), s.expression_id.as_deref())),
                );
                (edition.to_owned(), languages)
            })
            .filter(|(_, languages)| !languages.is_empty())
            .collect())
    }

    /// The expression each of `streams`, the audio streams of a file of
    /// `owner`, reads ([`link_streams`]), creating first the expressions of
    /// the work it needs and lacks.
    ///
    /// # Returns
    ///
    /// One entry per stream, in order: `None` for an extra, or for every
    /// stream when the edition or its expression is gone.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or the creating batch fails.
    pub(super) async fn link_file_streams(
        &self,
        owner: &FileOwner,
        streams: &[AudioStream],
    ) -> Result<Vec<Option<String>>> {
        let to_link: Vec<StreamToLink<'_>> = streams
            .iter()
            .map(|s| StreamToLink {
                language: s.language.as_deref(),
                reads: s.role.is_reading(),
                is_default: s.is_default,
            })
            .collect();
        let FileOwner::Edition(edition_id) = owner;
        self.link_streams_of(edition_id, &to_link).await
    }

    /// [`Self::link_file_streams`] over streams already read as
    /// [`StreamToLink`]s, for the edition `edition_id`.
    async fn link_streams_of(
        &self,
        edition_id: &str,
        streams: &[StreamToLink<'_>],
    ) -> Result<Vec<Option<String>>> {
        let unlinked = vec![None; streams.len()];
        if !streams.iter().any(|s| s.reads) {
            return Ok(unlinked);
        }
        let Some(edition) = editions::Entity::find_by_id(edition_id.to_owned())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(unlinked);
        };
        let Some(primary) = expressions::Entity::find_by_id(edition.expression_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(unlinked);
        };
        // The work's other expressions matter only when a reading states
        // a language; most files hold one stream in the edition's own.
        let work_expressions = if streams.iter().any(|s| s.reads && s.language.is_some()) {
            read_keyset(
                self,
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.eq(primary.work_id.clone())),
                &[expressions::Column::Id],
            )
            .await?
        } else {
            Vec::new()
        };
        let links = link_streams(&primary, &work_expressions, streams);
        self.create_stream_expressions(&links.new_expressions)
            .await?;
        Ok(links.expression_ids)
    }

    /// Inserts `rows`, each unless its id exists, in batches the minimum
    /// database profile takes. A row that lands without the links that
    /// asked for it (their batch failed) is the same row the next probe
    /// links to, since its id derives from what it is.
    async fn create_stream_expressions(&self, rows: &[NewExpression]) -> Result<()> {
        let now = now_str();
        for chunk in rows.chunks(LINKS_PER_BATCH) {
            let statements = chunk
                .iter()
                .map(|x| {
                    batch::exec(
                        "INSERT OR IGNORE INTO expressions \
                         (id, work_id, kind, language, abridgement, credit_key, created_at, \
                          updated_at) \
                         VALUES (?, ?, ?, ?, ?, '', ?, ?)",
                        vec![
                            batch::text(&x.id),
                            batch::text(&x.work_id),
                            batch::text(&x.kind),
                            batch::text(&x.language),
                            batch::text(&x.abridgement),
                            batch::text(&now),
                            batch::text(&now),
                        ],
                    )
                })
                .collect();
            let operation_id = format!("stream-expressions-{}", Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        Ok(())
    }

    /// One page of the reading streams (main and dubbed) of current probes
    /// that name no expression yet, in `(destination, storage key, stream
    /// index)` order after `after`: streams probed before links were
    /// recorded.
    async fn unlinked_streams(
        &self,
        after: Option<&StreamCursor>,
        limit: u64,
    ) -> Result<Vec<edition_file_streams::Model>> {
        let current = {
            // In scope here only: its `max` would shadow `Ord::max` below.
            use sea_orm::sea_query::ExprTrait;
            // The file's current probe, of an edition that still exists:
            // a removed edition's files stay until their release run, and
            // their streams can never be linked.
            Query::select()
            .expr(Expr::val(1))
            .from(edition_files::Entity)
            .inner_join(
                editions::Entity,
                Expr::col((editions::Entity, editions::Column::Id))
                    .equals((edition_files::Entity, edition_files::Column::OwnerId)),
            )
            .and_where(
                Expr::col((edition_files::Entity, edition_files::Column::OwnerKind)).eq("edition"),
            )
            .and_where(
                Expr::col((edition_files::Entity, edition_files::Column::Destination)).equals((
                    edition_file_streams::Entity,
                    edition_file_streams::Column::Destination,
                )),
            )
            .and_where(
                Expr::col((edition_files::Entity, edition_files::Column::StorageKey)).equals((
                    edition_file_streams::Entity,
                    edition_file_streams::Column::StorageKey,
                )),
            )
            .and_where(
                Expr::col((edition_files::Entity, edition_files::Column::ProbedAt)).equals((
                    edition_file_streams::Entity,
                    edition_file_streams::Column::ProbedAt,
                )),
            )
            .to_owned()
        };
        let mut query = edition_file_streams::Entity::find()
            .filter(edition_file_streams::Column::ExpressionId.is_null())
            .filter(edition_file_streams::Column::Role.is_in([
                bookclerk_tags::StreamRole::Main.as_str(),
                bookclerk_tags::StreamRole::Dub.as_str(),
            ]))
            .filter(Expr::exists(current))
            .order_by_asc(edition_file_streams::Column::Destination)
            .order_by_asc(edition_file_streams::Column::StorageKey)
            .order_by_asc(edition_file_streams::Column::StreamIndex)
            .limit(limit.max(1).min(self.result_row_cap()));
        if let Some((destination, key, index)) = after {
            query = query.filter(
                Condition::any()
                    .add(edition_file_streams::Column::Destination.gt(destination.as_str()))
                    .add(
                        Condition::all()
                            .add(edition_file_streams::Column::Destination.eq(destination.as_str()))
                            .add(edition_file_streams::Column::StorageKey.gt(key.as_str())),
                    )
                    .add(
                        Condition::all()
                            .add(edition_file_streams::Column::Destination.eq(destination.as_str()))
                            .add(edition_file_streams::Column::StorageKey.eq(key.as_str()))
                            .add(edition_file_streams::Column::StreamIndex.gt(*index)),
                    ),
            );
        }
        query.all(&self.db).await.map_err(LibraryError::Orm)
    }

    /// Whether any reading stream of a current probe, of an edition that
    /// still exists, names no expression yet, so the probe walk has links
    /// to fill in.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn has_unlinked_streams(&self) -> Result<bool> {
        Ok(!self.unlinked_streams(None, 1).await?.is_empty())
    }

    /// Links one page of reading streams of current probes that name no
    /// expression yet, in `(destination, storage key, stream index)`
    /// order, to the expressions they read, as a new probe would. Each link is written only while the stream's probe is
    /// still the file's current one and the stream is still unlinked.
    ///
    /// # Arguments
    ///
    /// * `after` - The previous page's [`LinkedStreams::last`]; `None` to
    ///   start.
    /// * `limit` - Most streams to read, further capped at the database's
    ///   result-row limit.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or a write fails.
    pub async fn link_unlinked_streams(
        &self,
        after: Option<&StreamCursor>,
        limit: u64,
    ) -> Result<LinkedStreams> {
        let page = self.unlinked_streams(after, limit).await?;
        let Some(last) = page.last() else {
            return Ok(LinkedStreams::default());
        };
        let last = (
            last.destination.clone(),
            last.storage_key.clone(),
            last.stream_index,
        );
        let mut files: BTreeMap<(String, String, String), Vec<i64>> = BTreeMap::new();
        for row in &page {
            files
                .entry((
                    row.destination.clone(),
                    row.storage_key.clone(),
                    row.probed_at.clone(),
                ))
                .or_default()
                .push(row.stream_index);
        }
        let mut statements = Vec::new();
        for ((destination, key, probed_at), wanted) in files {
            let Some(file) = edition_files::Entity::find_by_id((destination.clone(), key.clone()))
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
            else {
                continue;
            };
            if file.probed_at.as_deref() != Some(probed_at.as_str()) {
                continue;
            }
            let Some(FileOwner::Edition(edition_id)) =
                FileOwner::from_row(&file.owner_kind, file.owner_id)
            else {
                continue;
            };
            // Every stream of the probe, since the default one names the
            // edition's language when its expression does not.
            let streams = edition_file_streams::Entity::find()
                .filter(edition_file_streams::Column::Destination.eq(destination.as_str()))
                .filter(edition_file_streams::Column::StorageKey.eq(key.as_str()))
                .filter(edition_file_streams::Column::ProbedAt.eq(probed_at.as_str()))
                .order_by_asc(edition_file_streams::Column::StreamIndex)
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            let to_link: Vec<StreamToLink<'_>> = streams
                .iter()
                .map(|s| StreamToLink {
                    language: s.language.as_deref(),
                    reads: bookclerk_tags::StreamRole::parse(&s.role)
                        .is_some_and(bookclerk_tags::StreamRole::is_reading),
                    is_default: s.is_default != 0,
                })
                .collect();
            let links = self.link_streams_of(&edition_id, &to_link).await?;
            for (stream, link) in streams.iter().zip(links) {
                let Some(expression_id) = link else {
                    continue;
                };
                if !wanted.contains(&stream.stream_index) {
                    continue;
                }
                statements.push(batch::exec(
                    "UPDATE edition_file_streams SET expression_id = ? \
                     WHERE destination = ? AND storage_key = ? AND stream_index = ? \
                     AND probed_at = ? AND expression_id IS NULL",
                    vec![
                        batch::text(&expression_id),
                        batch::text(&destination),
                        batch::text(&key),
                        batch::int(stream.stream_index),
                        batch::text(&probed_at),
                    ],
                ));
            }
        }
        let mut linked = 0_u64;
        for chunk in statements.chunks(LINKS_PER_BATCH) {
            let operation_id = format!("stream-links-{}", Uuid::new_v4());
            let reply = self
                .execute_host_batch(batch::request(&operation_id, chunk.to_vec()))
                .await?;
            for index in 0..chunk.len() {
                linked += batch::rows_affected(&reply, index);
            }
        }
        Ok(LinkedStreams {
            linked,
            last: Some(last),
        })
    }
}

/// Unit tests for the pure linking rules: which expression each stream
/// reads and which expressions get created.
#[cfg(test)]
mod tests {
    use super::*;

    /// An expression of work `w1` with no credits.
    fn expression(id: &str, kind: &str, language: Option<&str>, abridgement: &str) -> expressions::Model {
        expressions::Model {
            id: id.into(),
            work_id: "w1".into(),
            kind: kind.into(),
            language: language.map(Into::into),
            abridgement: abridgement.into(),
            credit_key: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    /// A stream that reads the book, in `language`.
    fn reading(language: Option<&str>, is_default: bool) -> StreamToLink<'_> {
        StreamToLink {
            language,
            reads: true,
            is_default,
        }
    }

    /// The edition's own language leads; the rest follow in code order.
    #[test]
    fn an_editions_own_language_comes_first() {
        let languages = edition_languages(
            Some("English"),
            [
                (Some("fr"), Some("x3")),
                (None, Some("x1")),
                (Some("de"), None),
                (Some("de"), Some("x2")),
            ],
        );
        let pairs: Vec<(&str, Option<&str>)> = languages
            .iter()
            .map(|l| (l.language.as_str(), l.expression_id.as_deref()))
            .collect();
        assert_eq!(
            pairs,
            vec![("en", Some("x1")), ("de", Some("x2")), ("fr", Some("x3"))]
        );
        assert!(edition_languages(None, [(None, None)]).is_empty());
    }

    /// A stream in the edition's language, or in none, reads the primary.
    #[test]
    fn a_stream_in_the_editions_language_or_none_reads_the_primary() {
        let primary = expression("x1", "narration", Some("English"), "unabridged");
        let links = link_streams(
            &primary,
            std::slice::from_ref(&primary),
            &[reading(Some("en"), true), reading(None, false)],
        );
        assert_eq!(
            links.expression_ids,
            vec![Some("x1".to_string()), Some("x1".to_string())]
        );
        assert!(links.new_expressions.is_empty());
    }

    /// A commentary or description reads no expression.
    #[test]
    fn an_extra_reads_no_expression() {
        let primary = expression("x1", "narration", Some("en"), "unabridged");
        let commentary = StreamToLink {
            language: Some("de"),
            reads: false,
            is_default: false,
        };
        let links = link_streams(&primary, &[], &[reading(Some("en"), true), commentary]);
        assert_eq!(links.expression_ids, vec![Some("x1".to_string()), None]);
        assert!(links.new_expressions.is_empty());
    }

    /// Another language reads the work's only fitting expression, whatever
    /// its abridgement, and never one of another kind.
    #[test]
    fn another_language_reads_the_works_only_expression_in_it() {
        let primary = expression("x1", "narration", Some("en"), "unabridged");
        let german = expression("x2", "narration", Some("German"), "abridged");
        let text = expression("x3", "text", Some("de"), "unabridged");
        let links = link_streams(
            &primary,
            &[primary.clone(), german, text],
            &[reading(Some("en"), true), reading(Some("de"), false)],
        );
        assert_eq!(
            links.expression_ids,
            vec![Some("x1".to_string()), Some("x2".to_string())]
        );
        assert!(links.new_expressions.is_empty());
    }

    /// Two fitting expressions are told apart by the edition's abridgement.
    #[test]
    fn several_fitting_expressions_are_told_apart_by_abridgement() {
        let primary = expression("x1", "narration", Some("en"), "unabridged");
        let short = expression("x2", "narration", Some("de"), "abridged");
        let long = expression("x3", "narration", Some("de"), "unabridged");
        let links = link_streams(
            &primary,
            &[short, long],
            &[reading(Some("de"), false)],
        );
        assert_eq!(links.expression_ids, vec![Some("x3".to_string())]);
    }

    /// A missing language, or a tie, gets the created expression, made once.
    #[test]
    fn a_language_the_work_lacks_or_cannot_pick_gets_one_created_once() {
        let primary = expression("x1", "dramatisation", Some("en"), "unabridged");
        let links = link_streams(
            &primary,
            &[],
            &[
                reading(Some("en"), true),
                reading(Some("fr"), false),
                reading(Some("fr"), false),
            ],
        );
        assert_eq!(links.new_expressions.len(), 1);
        let created = &links.new_expressions[0];
        assert_eq!(created.kind, "dramatisation");
        assert_eq!(created.language, "fr");
        assert_eq!(created.abridgement, "unabridged");
        assert_eq!(created.work_id, "w1");
        assert_eq!(links.expression_ids[1].as_deref(), Some(created.id.as_str()));
        assert_eq!(links.expression_ids[2], links.expression_ids[1]);

        // Two equally good candidates: the created row, which then exists.
        let a = expression("x2", "dramatisation", Some("fr"), "unabridged");
        let b = expression("x3", "dramatisation", Some("fr"), "unabridged");
        let mut existing = expression(&created.id, "dramatisation", Some("fr"), "unabridged");
        existing.work_id = "w1".into();
        let again = link_streams(&primary, &[a, b, existing], &[reading(Some("fr"), false)]);
        assert_eq!(again.expression_ids, vec![Some(created.id.clone())]);
        assert!(again.new_expressions.is_empty());
    }

    /// With no primary language, the marked default stream's language
    /// counts as the edition's.
    #[test]
    fn an_unknown_primary_language_is_the_default_streams() {
        let primary = expression("x1", "text", None, "unknown");
        let links = link_streams(
            &primary,
            &[],
            &[reading(Some("de"), false), reading(Some("en"), true)],
        );
        assert_eq!(links.expression_ids[1].as_deref(), Some("x1"));
        assert_eq!(links.new_expressions.len(), 1);
        assert_eq!(links.new_expressions[0].kind, "narration");
        assert_eq!(links.new_expressions[0].language, "de");
    }

    /// With no stream marked default, the first stream's language counts as
    /// the edition's, but only when that stream reads the book.
    #[test]
    fn with_no_marked_default_the_first_stream_counts() {
        let primary = expression("x1", "narration", None, "unknown");
        let links = link_streams(
            &primary,
            &[],
            &[reading(Some("de"), false), reading(Some("en"), false)],
        );
        assert_eq!(links.expression_ids[0].as_deref(), Some("x1"));
        assert_eq!(links.new_expressions.len(), 1);
        assert_eq!(links.new_expressions[0].language, "en");

        let commentary = StreamToLink {
            language: Some("fr"),
            reads: false,
            is_default: false,
        };
        let links = link_streams(&primary, &[], &[commentary, reading(Some("de"), false)]);
        assert_eq!(links.expression_ids[0], None);
        assert_eq!(links.new_expressions.len(), 1);
        assert_eq!(links.new_expressions[0].language, "de");
    }

    /// A podcast's other language is created as original audio, the kind
    /// the schema stores for it.
    #[test]
    fn a_podcast_keeps_its_original_audio_kind() {
        let primary = expression("x1", "original_audio", Some("en"), "unabridged");
        let spanish = expression("x2", "original_audio", Some("es"), "unabridged");
        let links = link_streams(
            &primary,
            &[primary.clone(), spanish],
            &[reading(Some("en"), true), reading(Some("es"), false)],
        );
        assert_eq!(links.expression_ids[1].as_deref(), Some("x2"));

        let links = link_streams(&primary, &[], &[reading(Some("fr"), false)]);
        assert_eq!(links.new_expressions.len(), 1);
        assert_eq!(links.new_expressions[0].kind, "original_audio");
    }
}
