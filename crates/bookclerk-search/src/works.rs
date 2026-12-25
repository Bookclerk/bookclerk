//! The works search index: one document per held top-level work.
//!
//! `GET /api/library/works?q=` and `bookclerk library search` read it. It
//! is node-local, under `search_index_works/` in the files folder, and kept
//! current by the daemon's search consumer.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bookclerk_library::{LibraryStore, WorkSearchDoc};
use tantivy::collector::{Count, TopDocs};
use tantivy::query::Query;
use tantivy::schema::{
    Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, Value, STORED, STRING,
};
use tantivy::tokenizer::{LowerCaser, RawTokenizer, TextAnalyzer};
use tantivy::{doc, Index, IndexWriter, ReloadPolicy, TantivyDocument, TantivyError, Term};

use crate::index_dir::{
    discard_index, open_index, writer_error, BUSY_PAUSE_FIRST, BUSY_PAUSE_MAX, REFRESH_WRITER_HEAP,
    REPLACE_LOCK,
};
use crate::matching::{Fields, Matcher, Strictness};
use crate::text::{Folder, NameTokenizer};
use crate::{Result, SearchError, SearchText, WordMatch, WordRanking};

/// Version of the works document layout; a rebuild marker of another
/// version does not count. Bump it too when what a work's document says
/// changes: 5 names the narrators of the held recordings only.
const WORKS_SCHEMA_VERSION: u32 = 5;

/// Tokenizer of the identifiers field: the whole value, lowercased, so a
/// query's `B0DUNE` matches the stored `b0dune`.
const IDENTIFIER_TOKENIZER: &str = "raw_lower";

/// Tokenizer of the name fields ([`NameTokenizer`]).
const NAME_TOKENIZER: &str = "names";

/// Works read per page by a rebuild.
const REBUILD_PAGE: u64 = 100;

/// Writer heap of a rebuild.
const REBUILD_WRITER_HEAP: usize = 50_000_000;

/// Name of the file a finished rebuild leaves in the index directory.
fn complete_marker() -> String {
    format!("bookclerk-works-complete-v{WORKS_SCHEMA_VERSION}")
}

/// Name of the file the first finished rebuild leaves in the index
/// directory. Unlike [`complete_marker`], [`WorkSearchIndex::mark_incomplete`]
/// keeps it: once a full build has committed, searches answer from the
/// index while a later rebuild runs.
fn built_marker() -> String {
    format!("bookclerk-works-built-v{WORKS_SCHEMA_VERSION}")
}

/// One work a search found.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkHit {
    /// The top-level work's id.
    pub work_id: String,
    /// The work's title, as indexed.
    pub title: String,
    /// Tantivy relevance score; higher is a better match.
    pub score: f32,
}

/// One window of a query's matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkMatches {
    /// Work ids in the window, best match first.
    pub ids: Vec<String>,
    /// How many documents the query matches in all.
    pub total: usize,
}

/// The works schema and its fields, in [`WorkSearchIndex`] field order.
fn works_schema() -> (Schema, [Field; 8]) {
    let mut builder = Schema::builder();
    let names = || {
        TextOptions::default().set_indexing_options(
            TextFieldIndexing::default()
                .set_tokenizer(NAME_TOKENIZER)
                .set_index_option(IndexRecordOption::WithFreqsAndPositions),
        )
    };
    let whole = || {
        TextOptions::default().set_indexing_options(
            TextFieldIndexing::default()
                .set_tokenizer(IDENTIFIER_TOKENIZER)
                .set_index_option(IndexRecordOption::Basic),
        )
    };
    let work_id = builder.add_text_field("work_id", STRING | STORED);
    let title = builder.add_text_field("title", names() | STORED);
    let other_titles = builder.add_text_field("other_titles", names());
    let authors = builder.add_text_field("authors", names());
    let narrators = builder.add_text_field("narrators", names());
    let series = builder.add_text_field("series", names());
    let identifiers = builder.add_text_field("identifiers", whole());
    let whole_titles = builder.add_text_field("whole_titles", whole());
    (
        builder.build(),
        [
            work_id,
            title,
            other_titles,
            authors,
            narrators,
            series,
            identifiers,
            whole_titles,
        ],
    )
}

/// Maps any displayable error to [`SearchError::Index`].
fn index_error(err: impl std::fmt::Display) -> SearchError {
    SearchError::Index(err.to_string())
}

/// A page's scored document addresses and the committed generation they refer to.
#[derive(Clone)]
pub struct WorkMatchWindow {
    /// Reader generation used to score the matches.
    searcher: tantivy::Searcher,
    /// Field containing the stored work id.
    field: Field,
    /// Addresses in descending score order, starting at the requested offset.
    addresses: Arc<[tantivy::DocAddress]>,
    /// Stored-document reads made by this window and its blocking-task clones.
    #[cfg(test)]
    reads: Arc<std::sync::atomic::AtomicUsize>,
    /// Number of matches before scoping and pagination.
    pub total: usize,
}

impl WorkMatchWindow {
    /// Decodes only the requested part of this window.
    ///
    /// # Errors
    ///
    /// Returns an index error if the stored document cannot be read.
    fn read(&self, skip: usize, take: usize) -> Result<Vec<String>> {
        self.addresses
            .iter()
            .skip(skip)
            .take(take)
            .map(|address| {
                #[cfg(test)]
                self.reads
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let document: TantivyDocument = self.searcher.doc(*address).map_err(index_error)?;
                document
                    .get_first(self.field)
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                    .ok_or_else(|| SearchError::Index("missing stored work id".into()))
            })
            .collect()
    }

    /// Decodes a bounded batch of work ids off the async executor.
    ///
    /// # Errors
    ///
    /// Returns an index error when stored documents cannot be read.
    pub async fn ids(&self, skip: usize, take: usize) -> Result<Vec<String>> {
        let window = self.clone();
        tokio::task::spawn_blocking(move || window.read(skip, take))
            .await
            .map_err(index_error)?
    }
}

/// A reader for the committed index files named by Tantivy's metadata.
struct ReadGeneration {
    /// The bytes of the last atomically published meta.json.
    metadata: Vec<u8>,
    /// The open index, including its query parser configuration.
    works: WorkSearchIndex,
    /// The generation to share with queries started before the next commit.
    searcher: tantivy::Searcher,
}

/// Most recently read works index on this daemon. A change of directory
/// (including a library switch) or committed metadata replaces the entry.
static CURRENT_READER: Mutex<Option<Arc<ReadGeneration>>> = Mutex::new(None);

/// On-disk Tantivy index of works.
pub struct WorkSearchIndex {
    /// Index directory, where the rebuild marker lives.
    dir: PathBuf,
    /// The open index.
    index: Index,
    /// Stored work id; refreshes delete by it.
    work_id: Field,
    /// The fields a query reads.
    fields: Fields,
}

impl WorkSearchIndex {
    /// Opens or creates the works index in `dir`, replacing an index of
    /// another layout.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the directory or index cannot be
    /// opened.
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).map_err(index_error)?;
        let (schema, _) = works_schema();
        let index = match open_index(dir, schema.clone()) {
            Err(TantivyError::SchemaError(_)) => {
                let _replacing = REPLACE_LOCK
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match open_index(dir, schema.clone()) {
                    Err(TantivyError::SchemaError(_)) => {
                        discard_index(dir)?;
                        open_index(dir, schema)
                    }
                    other => other,
                }
            }
            other => other,
        }
        .map_err(index_error)?;
        Ok(Self::with_index(dir, index))
    }

    /// Opens the index in `dir` for searching only: nothing is created or
    /// replaced, so a search never races a writer over the directory.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::NotReady`] when `dir` holds no index of the
    /// current layout (the rebuild has not run yet), or
    /// [`SearchError::Index`] when it cannot be opened.
    pub fn open_for_search(dir: &Path) -> Result<Self> {
        // Events can write documents before the first rebuild has
        // committed; until it has, the index holds only some works.
        if !dir.join(built_marker()).is_file() || !dir.join("meta.json").is_file() {
            return Err(SearchError::NotReady);
        }
        let (schema, _) = works_schema();
        match open_index(dir, schema) {
            Ok(index) => Ok(Self::with_index(dir, index)),
            Err(TantivyError::SchemaError(_)) => Err(SearchError::NotReady),
            Err(err) => Err(index_error(err)),
        }
    }

    /// Wraps an open index of the works schema, registering its tokenizers.
    fn with_index(dir: &Path, index: Index) -> Self {
        index.tokenizers().register(
            IDENTIFIER_TOKENIZER,
            TextAnalyzer::builder(RawTokenizer::default())
                .filter(LowerCaser)
                .build(),
        );
        index.tokenizers().register(NAME_TOKENIZER, NameTokenizer);
        let (
            _,
            [work_id, title, other_titles, authors, narrators, series, identifiers, whole_titles],
        ) = works_schema();
        Self {
            dir: dir.to_path_buf(),
            index,
            work_id,
            fields: Fields {
                title,
                other_titles,
                authors,
                narrators,
                series,
                identifiers,
                whole_titles,
            },
        }
    }

    /// True when a full rebuild of the current layout has finished in `dir`.
    #[must_use]
    pub fn is_complete(dir: &Path) -> bool {
        dir.join(complete_marker()).is_file()
    }

    /// Forgets that the index was fully rebuilt, so the daemon queues a new
    /// rebuild.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the marker cannot be removed.
    pub fn mark_incomplete(&self) -> Result<()> {
        match std::fs::remove_file(self.dir.join(complete_marker())) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(index_error(err)),
        }
    }

    /// Replaces the documents of `work_ids` with what the library holds
    /// now: a held work's document is written again, and an unheld or
    /// missing work's is removed.
    ///
    /// # Returns
    ///
    /// How many documents were written.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Busy`] when another writer holds the index,
    /// or the library or index error.
    pub async fn refresh_works(
        &self,
        library: &LibraryStore,
        work_ids: &[String],
    ) -> Result<usize> {
        // Two episodes of one show resolve to the same document.
        let mut docs = Vec::new();
        let mut tops = Vec::new();
        for (top, doc) in library.work_search_documents(work_ids).await? {
            tops.push(top);
            docs.extend(doc);
        }
        let mut writer = self
            .index
            .writer_with_num_threads(1, REFRESH_WRITER_HEAP)
            .map_err(writer_error)?;
        for top in &tops {
            writer.delete_term(Term::from_field_text(self.work_id, top));
        }
        for doc in &docs {
            self.add(&mut writer, doc)?;
        }
        writer.commit().map_err(index_error)?;
        writer.wait_merging_threads().map_err(index_error)?;
        Ok(docs.len())
    }

    /// Rebuilds the whole index from the library, walking every top-level
    /// work in pages, then leaves the rebuild marker.
    ///
    /// # Returns
    ///
    /// How many documents were written.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Busy`] when another writer holds the index,
    /// or the library or index error.
    pub async fn rebuild(&self, library: &LibraryStore) -> Result<usize> {
        let mut writer = self
            .index
            .writer(REBUILD_WRITER_HEAP)
            .map_err(writer_error)?;
        writer.delete_all_documents().map_err(index_error)?;
        let mut after: Option<String> = None;
        let mut count = 0usize;
        loop {
            let ids = library
                .top_level_work_ids_page(after.as_deref(), REBUILD_PAGE)
                .await?;
            let Some(last) = ids.last().cloned() else {
                break;
            };
            for (_, doc) in library.work_search_documents(&ids).await? {
                if let Some(doc) = doc {
                    self.add(&mut writer, &doc)?;
                    count += 1;
                }
            }
            after = Some(last);
        }
        writer.commit().map_err(index_error)?;
        std::fs::write(self.dir.join(built_marker()), b"").map_err(index_error)?;
        std::fs::write(self.dir.join(complete_marker()), b"").map_err(index_error)?;
        Ok(count)
    }

    /// [`Self::rebuild`], waiting while another writer holds the index.
    ///
    /// A running daemon refreshes this index from library events, and each
    /// refresh holds the writer for a moment. A rebuild that finds the
    /// index busy has written nothing, so it pauses (100 ms, doubling to
    /// 2 s) and tries again until `max_wait` has passed.
    ///
    /// # Arguments
    ///
    /// * `library` - The library the works are read from.
    /// * `max_wait` - How long to keep trying while the index is busy.
    ///
    /// # Returns
    ///
    /// How many documents were written.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Busy`] when the index is still busy after
    /// `max_wait`, and any other error of [`Self::rebuild`] at once.
    pub async fn rebuild_waiting(
        &self,
        library: &LibraryStore,
        max_wait: std::time::Duration,
    ) -> Result<usize> {
        let deadline = tokio::time::Instant::now() + max_wait;
        let mut pause = BUSY_PAUSE_FIRST;
        loop {
            match self.rebuild(library).await {
                Err(SearchError::Busy) if tokio::time::Instant::now() + pause <= deadline => {
                    tokio::time::sleep(pause).await;
                    pause = (pause * 2).min(BUSY_PAUSE_MAX);
                }
                outcome => return outcome,
            }
        }
    }

    /// Writes `works` as the whole index, for works that come from
    /// somewhere else than a library.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Busy`] when another writer holds the index,
    /// or [`SearchError::Index`] when it cannot be written.
    pub fn replace_with(&self, works: &[WorkSearchDoc]) -> Result<()> {
        let mut writer = self
            .index
            .writer_with_num_threads(1, REFRESH_WRITER_HEAP)
            .map_err(writer_error)?;
        writer.delete_all_documents().map_err(index_error)?;
        for work in works {
            self.add(&mut writer, work)?;
        }
        writer.commit().map_err(index_error)?;
        writer.wait_merging_threads().map_err(index_error)?;
        std::fs::write(self.dir.join(built_marker()), b"").map_err(index_error)
    }

    /// Adds one work's document.
    fn add(&self, writer: &mut IndexWriter, work: &WorkSearchDoc) -> Result<()> {
        let fields = &self.fields;
        let mut document = doc!(
            self.work_id => work.work_id.clone(),
            fields.title => work.title.clone(),
            fields.other_titles => work.other_titles.join("\n"),
            fields.authors => work.authors.join("\n"),
            fields.narrators => work.narrators.join("\n"),
            fields.series => work.series.join("\n"),
        );
        let mut folder = Folder::new();
        for id in &work.identifiers {
            document.add_text(fields.identifiers, folder.code(id));
        }
        for title in std::iter::once(&work.title).chain(&work.other_titles) {
            document.add_text(fields.whole_titles, folder.name_key(title));
        }
        writer.add_document(document).map_err(index_error)?;
        Ok(())
    }

    /// Opens the index in `dir` for searching and reads one window of a
    /// query's matches without blocking the caller's task (see
    /// [`Self::open_for_search`] and [`Self::match_ids`]).
    ///
    /// # Errors
    ///
    /// Propagates open and read failures.
    pub async fn open_and_match_ids(
        dir: PathBuf,
        query: String,
        offset: usize,
        limit: usize,
    ) -> Result<WorkMatches> {
        tokio::task::spawn_blocking(move || {
            Self::open_for_search(&dir)?.match_ids(&query, offset, limit)
        })
        .await
        .map_err(|err| SearchError::Index(format!("search task join error: {err}")))?
    }

    /// The work ids of the `limit` matches of `raw_query` after the first
    /// `offset`, best first (ties in index order), and the total match
    /// count. Only the window's documents are read. Blocking.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the index cannot be read.
    pub fn match_ids(&self, raw_query: &str, offset: usize, limit: usize) -> Result<WorkMatches> {
        let searcher = self.searcher()?;
        let window = self.window(searcher, raw_query, offset, limit)?;
        Ok(WorkMatches {
            total: window.total,
            ids: window.read(0, limit.max(1))?,
        })
    }

    /// Opens a reader for the current committed state.
    fn searcher(&self) -> Result<tantivy::Searcher> {
        self.index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map(|reader: tantivy::IndexReader| reader.searcher())
            .map_err(index_error)
    }

    /// Scores the requested range. The returned window decodes stored work ids on demand.
    fn window(
        &self,
        searcher: tantivy::Searcher,
        raw_query: &str,
        offset: usize,
        limit: usize,
    ) -> Result<WorkMatchWindow> {
        let read = SearchText::parse(raw_query);
        let Some((query, _)) = self.best_query(&searcher, &read)? else {
            return Ok(WorkMatchWindow {
                searcher,
                field: self.work_id,
                addresses: Arc::from([]),
                #[cfg(test)]
                reads: Arc::default(),
                total: 0,
            });
        };
        // A cursor's offset comes from the client; past the indexed
        // documents it can only yield an empty window, so clamp it before
        // it sizes the collector.
        let offset = offset.min(usize::try_from(searcher.num_docs()).unwrap_or(usize::MAX));
        let window = TopDocs::with_limit(limit.max(1))
            .and_offset(offset)
            .order_by_score();
        let (total, docs) = searcher
            .search(&query, &(Count, window))
            .map_err(index_error)?;
        Ok(WorkMatchWindow {
            searcher,
            field: self.work_id,
            addresses: docs.into_iter().map(|(_, addr)| addr).collect(),
            #[cfg(test)]
            reads: Arc::default(),
            total,
        })
    }

    /// Scores matches against a shared committed reader on a blocking thread.
    /// Each request pins its generation while reading further filtered hits.
    ///
    /// # Errors
    ///
    /// Returns a readiness or index error.
    pub async fn cached_window(
        dir: PathBuf,
        query: String,
        offset: usize,
        limit: usize,
    ) -> Result<WorkMatchWindow> {
        tokio::task::spawn_blocking(move || {
            let generation = Self::current_generation(&dir)?;
            generation
                .works
                .window(generation.searcher.clone(), &query, offset, limit)
        })
        .await
        .map_err(index_error)?
    }

    /// Everything the words of `text` find, scored, read from the shared
    /// committed reader on a blocking thread.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::NotReady`] before the first build, or
    /// [`SearchError::Index`] when the index cannot be read.
    pub async fn cached_ranking(dir: PathBuf, text: SearchText) -> Result<WordRanking> {
        tokio::task::spawn_blocking(move || {
            let generation = Self::current_generation(&dir)?;
            generation.works.ranking_in(&generation.searcher, &text)
        })
        .await
        .map_err(index_error)?
    }

    /// The shared reader of `dir`'s last commit, opened when it changed.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::NotReady`] before the first build, or
    /// [`SearchError::Index`] when the index cannot be opened.
    fn current_generation(dir: &Path) -> Result<Arc<ReadGeneration>> {
        let mut current = CURRENT_READER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !dir.join(built_marker()).is_file() {
            return Err(SearchError::NotReady);
        }
        let metadata = std::fs::read(dir.join("meta.json")).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                SearchError::NotReady
            } else {
                index_error(err)
            }
        })?;
        if let Some(held) = current
            .as_ref()
            .filter(|held| held.works.dir == dir && held.metadata == metadata)
        {
            return Ok(Arc::clone(held));
        }
        let works = Self::open_for_search(dir)?;
        let searcher = works.searcher()?;
        let generation = Arc::new(ReadGeneration {
            metadata,
            works,
            searcher,
        });
        *current = Some(Arc::clone(&generation));
        Ok(generation)
    }

    /// Everything the words of `text` find, scored. Blocking.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the index cannot be read.
    pub fn ranking(&self, text: &SearchText) -> Result<WordRanking> {
        self.ranking_in(&self.searcher()?, text)
    }

    /// [`Self::ranking`] over an open generation.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the index cannot be read.
    fn ranking_in(&self, searcher: &tantivy::Searcher, text: &SearchText) -> Result<WordRanking> {
        let conditions = Matcher::new(searcher, self.fields).conditions(text)?;
        let allowed = match conditions {
            Some(query) => Some(
                self.scores(searcher, query.as_ref())?
                    .into_iter()
                    .map(|found| found.work_id)
                    .collect(),
            ),
            None => None,
        };
        let Some((query, strictness)) = self.best_query(searcher, text)? else {
            return Ok(WordRanking {
                allowed,
                ..WordRanking::default()
            });
        };
        Ok(WordRanking {
            matches: self.scores(searcher, query.as_ref())?,
            every_word: strictness == Strictness::EveryWord,
            allowed,
        })
    }

    /// Every match of `query` with its score, best first.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the index cannot be read.
    fn scores(&self, searcher: &tantivy::Searcher, query: &dyn Query) -> Result<Vec<WordMatch>> {
        let all = usize::try_from(searcher.num_docs()).unwrap_or(usize::MAX);
        let mut docs = searcher
            .search(query, &TopDocs::with_limit(all.max(1)).order_by_score())
            .map_err(index_error)?;
        // Stored documents are compressed in blocks; in address order each
        // block is opened once.
        docs.sort_by_key(|(_, address)| *address);
        let mut found = Vec::with_capacity(docs.len());
        for (score, address) in docs {
            let document: TantivyDocument = searcher.doc(address).map_err(index_error)?;
            let work_id = document
                .get_first(self.work_id)
                .and_then(|v| v.as_str())
                .ok_or_else(|| SearchError::Index("missing stored work id".into()))?
                .to_owned();
            found.push(WordMatch { work_id, score });
        }
        found.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.work_id.cmp(&b.work_id))
        });
        Ok(found)
    }

    /// The index query of `text`: works that hold every word, or any of
    /// them when none holds all. `None` when it asks for nothing.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the index cannot be read.
    fn best_query(
        &self,
        searcher: &tantivy::Searcher,
        text: &SearchText,
    ) -> Result<Option<(Box<dyn Query>, Strictness)>> {
        let mut matcher = Matcher::new(searcher, self.fields);
        let Some(every) = matcher.query(text, Strictness::EveryWord)? else {
            return Ok(None);
        };
        if searcher.search(&every, &Count).map_err(index_error)? > 0 {
            return Ok(Some((every, Strictness::EveryWord)));
        }
        Ok(matcher
            .query(text, Strictness::AnyWord)?
            .map(|any| (any, Strictness::AnyWord)))
    }

    /// The best `limit` matches of `raw_query` with their titles, best
    /// first; a `limit` of 0 returns every match. Blocking.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the index cannot be read.
    pub fn search(&self, raw_query: &str, limit: usize) -> Result<Vec<WorkHit>> {
        let searcher = self.searcher()?;
        let read = SearchText::parse(raw_query);
        let Some((query, _)) = self.best_query(&searcher, &read)? else {
            return Ok(Vec::new());
        };
        // `TopDocs` refuses a zero limit, so "every match" is capped at the
        // index size instead.
        let top = match limit {
            0 => usize::try_from(searcher.num_docs()).unwrap_or(usize::MAX),
            n => n,
        };
        if top == 0 {
            return Ok(Vec::new());
        }
        let docs = searcher
            .search(&query, &TopDocs::with_limit(top).order_by_score())
            .map_err(index_error)?;
        let mut hits = Vec::with_capacity(docs.len());
        for (score, addr) in docs {
            let doc: TantivyDocument = searcher.doc(addr).map_err(index_error)?;
            let text = |field: Field| {
                doc.get_first(field)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string()
            };
            hits.push(WorkHit {
                work_id: text(self.work_id),
                title: text(self.fields.title),
                score,
            });
        }
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use bookclerk_library::NewBook;

    use super::*;

    /// A library with an account and `books` scanned onto it; returns the
    /// works in the same order.
    async fn library_with(books: &[(&str, &str, &str)]) -> (LibraryStore, Vec<String>) {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let mut works = Vec::new();
        for (asin, title, author) in books {
            let mut book = NewBook::minimal(*asin, "acct", "us", *title);
            book.authors = Some((*author).into());
            let saved = library.upsert_book(&book).await.unwrap();
            works.push(
                library
                    .work_of_holding(&saved.holding_id)
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        (library, works)
    }

    /// Every match of `q` in `index`, best first.
    fn ids(index: &WorkSearchIndex, q: &str) -> Vec<String> {
        index.match_ids(q, 0, 1000).unwrap().ids
    }

    #[tokio::test]
    async fn a_rebuild_finds_works_by_title_author_and_id() {
        let dir = tempfile::tempdir().unwrap();
        let (library, works) = library_with(&[
            ("B0HOBBIT", "The Hobbit", "J. R. R. Tolkien"),
            ("B0DUNE", "Dune", "Frank Herbert"),
        ])
        .await;
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        assert!(!WorkSearchIndex::is_complete(dir.path()));
        assert_eq!(index.rebuild(&library).await.unwrap(), 2);
        assert!(WorkSearchIndex::is_complete(dir.path()));
        assert_eq!(ids(&index, "hobbit"), [works[0].clone()]);
        assert_eq!(ids(&index, "herbert"), [works[1].clone()]);
        assert_eq!(ids(&index, "b0dune"), [works[1].clone()]);
        assert!(ids(&index, "   ").is_empty());
        assert!(ids(&index, "nothing-like-it").is_empty());
        assert_eq!(ids(&index, "identifiers:B0DUNE"), [works[1].clone()]);
        assert_eq!(ids(&index, "asin:B0DUNE"), [works[1].clone()]);
        assert_eq!(ids(&index, "author:herbert"), [works[1].clone()]);
        assert_eq!(
            ids(&index, "dune acquired finished"),
            [works[1].clone()],
            "the title search's shortcuts are plain words here"
        );
        assert!(ids(&index, "[bio]").is_empty(), "brackets are not syntax");
        let found = WorkSearchIndex::open_and_match_ids(
            dir.path().to_path_buf(),
            "tolkien OR herbert".into(),
            1,
            5,
        )
        .await
        .unwrap();
        assert_eq!(found.total, 2);
        assert_eq!(found.ids.len(), 1, "the window skips the first match");
        index.mark_incomplete().unwrap();
        index.mark_incomplete().unwrap();
        assert!(!WorkSearchIndex::is_complete(dir.path()));
    }

    #[tokio::test]
    async fn broad_keyword_pages_decode_forty_stored_documents_each() {
        let dir = tempfile::tempdir().unwrap();
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        let mut writer = index
            .index
            .writer_with_num_threads(1, REFRESH_WRITER_HEAP)
            .unwrap();
        for n in 0..1_040 {
            let mut document = TantivyDocument::default();
            document.add_text(index.work_id, format!("work-{n:04}"));
            document.add_text(index.fields.title, "Tale");
            writer.add_document(document).unwrap();
        }
        writer.commit().unwrap();
        writer.wait_merging_threads().unwrap();
        std::fs::write(dir.path().join(built_marker()), b"").unwrap();

        let mut seen = std::collections::BTreeSet::new();
        for offset in [0, 40] {
            let page =
                WorkSearchIndex::cached_window(dir.path().to_owned(), "tale".into(), offset, 1_000)
                    .await
                    .unwrap();
            assert_eq!(page.total, 1_040);
            assert_eq!(page.reads.load(std::sync::atomic::Ordering::Relaxed), 0);
            for id in page.ids(0, 40).await.unwrap() {
                assert!(seen.insert(id));
            }
            assert_eq!(page.reads.load(std::sync::atomic::Ordering::Relaxed), 40);
        }
        assert_eq!(seen.len(), 80);
    }

    #[tokio::test]
    async fn cached_pages_pin_committed_documents_and_use_disjoint_windows() {
        let dir = tempfile::tempdir().unwrap();
        let (library, _) = library_with(&[
            ("B0A", "Tale A", "Ann"),
            ("B0B", "Tale B", "Ann"),
            ("B0C", "Tale C", "Ann"),
            ("B0D", "Tale D", "Ann"),
        ])
        .await;
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        index.rebuild(&library).await.unwrap();
        let window = |offset| {
            WorkSearchIndex::cached_window(dir.path().to_owned(), "tale".into(), offset, 1000)
        };
        let first = window(0).await.unwrap();
        let second = window(2).await.unwrap();
        let first_pair = first.ids(0, 2).await.unwrap();
        let second_pair = second.ids(0, 2).await.unwrap();
        assert_eq!(first_pair.len(), 2);
        assert_eq!(second_pair.len(), 2);
        assert!(first_pair.iter().all(|id| !second_pair.contains(id)));
        library
            .remove_account_holdings("audible", "acct", bookclerk_library::HoldingSelection::All)
            .await
            .unwrap();
        index.rebuild(&library).await.unwrap();
        assert_eq!(window(0).await.unwrap().total, 0);
        assert_eq!(first.ids(2, 2).await.unwrap(), second_pair);
    }

    #[tokio::test]
    async fn a_refresh_adds_a_held_work_and_drops_an_unheld_one() {
        let dir = tempfile::tempdir().unwrap();
        let (library, works) = library_with(&[("B0DUNE", "Dune", "Frank Herbert")]).await;
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        assert_eq!(index.refresh_works(&library, &works).await.unwrap(), 1);
        assert_eq!(index.refresh_works(&library, &works).await.unwrap(), 1);
        assert_eq!(ids(&index, "dune"), works, "written once");
        library
            .remove_account_holdings("audible", "acct", bookclerk_library::HoldingSelection::All)
            .await
            .unwrap();
        assert_eq!(index.refresh_works(&library, &works).await.unwrap(), 0);
        assert!(ids(&index, "dune").is_empty());
    }

    #[test]
    fn a_search_before_the_first_build_is_not_ready() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("search_index_works");
        assert!(matches!(
            WorkSearchIndex::open_for_search(&missing),
            Err(SearchError::NotReady)
        ));
        assert!(!missing.exists(), "a search creates nothing");
        assert!(WorkSearchIndex::open_for_search(dir.path()).is_err());
    }

    #[tokio::test]
    async fn a_search_waits_for_the_first_build_and_survives_a_later_one() {
        let dir = tempfile::tempdir().unwrap();
        let (library, works) = library_with(&[("B0DUNE", "Dune", "Frank Herbert")]).await;
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        // An event writes a document before any rebuild has finished.
        index.refresh_works(&library, &works).await.unwrap();
        assert!(matches!(
            WorkSearchIndex::open_for_search(dir.path()),
            Err(SearchError::NotReady)
        ));
        index.rebuild(&library).await.unwrap();
        index.mark_incomplete().unwrap();
        let found = WorkSearchIndex::open_and_match_ids(
            dir.path().to_path_buf(),
            "dune".into(),
            usize::MAX,
            10,
        )
        .await
        .unwrap();
        assert_eq!(found.total, 1, "searchable while a rebuild is due");
        assert!(
            found.ids.is_empty(),
            "an offset past the end is an empty window"
        );
        // A show's episodes, or a repeated id, write one document.
        let twice = [works[0].clone(), works[0].clone()];
        assert_eq!(index.refresh_works(&library, &twice).await.unwrap(), 1);
        assert_eq!(ids(&index, "dune"), works);
    }

    #[tokio::test]
    async fn a_search_returns_titles_best_first() {
        let dir = tempfile::tempdir().unwrap();
        let (library, works) = library_with(&[
            ("B0HOBBIT", "The Hobbit", "J. R. R. Tolkien"),
            ("B0SILM", "The Silmarillion", "J. R. R. Tolkien"),
        ])
        .await;
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        index.rebuild(&library).await.unwrap();
        let hits = index.search("hobbit", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].work_id, works[0]);
        assert_eq!(hits[0].title, "The Hobbit");
        assert_eq!(index.search("tolkien", 0).unwrap().len(), 2, "0 = all");
        assert_eq!(index.search("tolkien", 1).unwrap().len(), 1);
        assert!(index.search("  ", 0).unwrap().is_empty());
        let empty = tempfile::tempdir().unwrap();
        let none = WorkSearchIndex::open(empty.path()).unwrap();
        assert!(none.search("tolkien", 0).unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_name_is_found_however_it_is_typed() {
        let dir = tempfile::tempdir().unwrap();
        let (library, works) = library_with(&[
            (
                "B0STONE",
                "Harry Potter and the Sorcerer's Stone",
                "J.K. Rowling",
            ),
            ("B0MESSIAH", "Dune: Messiah", "Frank Herbert"),
            ("B0MIS", "Les Mis\u{e9}rables", "Victor Hugo"),
            ("B0SPIDER", "Spider-Man", "Stan Lee"),
            ("B0FOUND", "Foundation", "Isaac Asimov"),
        ])
        .await;
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        index.rebuild(&library).await.unwrap();
        for (typed, wanted) in [
            ("Sorcerer's Stone", 0),
            ("sorcerers stone", 0),
            ("author:\"JK Rowling\"", 0),
            ("j k rowling", 0),
            ("Dune: Messiah", 1),
            ("dune mess", 1),
            ("les miserables", 2),
            ("spiderman", 3),
            ("foundatio", 4),
            ("foundations", 4),
            ("asimof", 4),
            ("the foundation of", 4),
            ("Herbert, Frank", 1),
        ] {
            assert_eq!(ids(&index, typed), [works[wanted].clone()], "{typed}");
        }
        assert!(ids(&index, "dune -messiah").is_empty());
        assert!(ids(&index, "title:herbert").is_empty());
    }

    #[tokio::test]
    async fn the_title_that_is_the_query_leads_and_every_word_is_wanted() {
        let dir = tempfile::tempdir().unwrap();
        let (library, works) = library_with(&[
            ("B0ENC", "The Dune Encyclopedia", "Willis McNelly"),
            ("B0DUNE", "Dune", "Frank Herbert"),
            ("B0JUNE", "June", "Gerbrand Bakker"),
            ("B0WHITE", "White Sand", "Brandon Sanderson"),
        ])
        .await;
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        index.rebuild(&library).await.unwrap();
        assert_eq!(
            ids(&index, "dune"),
            [works[1].clone(), works[0].clone()],
            "a word the library has is never read as a typo"
        );
        let read = |q: &str| index.ranking(&SearchText::parse(q)).unwrap();
        let whole = read("dune");
        assert!(whole.every_word);
        assert!(whole.matches[0].score > 0.95, "{whole:?}");
        assert!(whole.matches[1].score < 0.95, "{whole:?}");
        // No work holds all of it: the ones that hold some, by how much.
        let some = read("white desert dune herbert");
        assert!(!some.every_word);
        assert_eq!(some.matches[0].work_id, works[1]);
        assert!(some.matches[0].score < 0.9, "{some:?}");
        // What a work found by meaning has to pass too.
        let fielded = read("desert author:herbert");
        assert_eq!(
            fielded.allowed,
            Some(std::collections::HashSet::from([works[1].clone()]))
        );
        assert!(read("desert").allowed.is_none());
    }
}
