//! The works search index: one document per held top-level work.
//!
//! `GET /api/library/works?q=` and `bookclerk library search` read it. It
//! is node-local, under `search_index_works/` in the files folder, and kept
//! current by the daemon's search consumer.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bookclerk_library::{LibraryStore, WorkSearchDoc};
use tantivy::collector::{Count, TopDocs};
use tantivy::query::{Query, TermQuery};
use tantivy::schema::{
    Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, Value, FAST, STORED, STRING,
};
use tantivy::tokenizer::{LowerCaser, RawTokenizer, TextAnalyzer};
use tantivy::{
    doc, DocId, Index, IndexWriter, ReloadPolicy, SegmentReader, TantivyDocument, TantivyError,
    Term,
};

use crate::index_dir::{
    discard_index, open_index, writer_error, BUSY_PAUSE_FIRST, BUSY_PAUSE_MAX, REFRESH_WRITER_HEAP,
    REPLACE_LOCK,
};
use crate::matching::{Fields, Matcher, Strictness};
use crate::text::{
    language_key, metadata_key, spoken_value, Folder, NameTokenizer, SpokenTokenizer, TextTokenizer,
};
use crate::{blend, Result, SearchError, SearchText, WordMatch, WordRanking};

/// Version of the works document layout; a rebuild marker of another
/// version does not count. Bump it too when what a work's document says
/// changes. Version 9 keeps ordinals, language codes and media whole.
const WORKS_SCHEMA_VERSION: u32 = 9;

/// Tokenizer of the identifiers field: the whole value, lowercased, so a
/// query's `B0DUNE` matches the stored `b0dune`.
const IDENTIFIER_TOKENIZER: &str = "raw_lower";

/// Tokenizer of the name fields ([`NameTokenizer`]).
const NAME_TOKENIZER: &str = "names";

/// Tokenizer of the book text field ([`TextTokenizer`]).
const TEXT_TOKENIZER: &str = "book_text";

/// Tokenizer of the spoken words field ([`SpokenTokenizer`]).
const SPOKEN_TOKENIZER: &str = "spoken_words";

/// Most books a query's words find in the books' texts. Past the best
/// thousand a book holds too little of the query to be worth a page.
const MAX_TEXT_MATCHES: usize = 1_000;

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
    /// How well it matches, as [`blend`] scores it; higher is better.
    pub score: f32,
}

/// The works schema and its fields, in [`WorkSearchIndex`] field order.
fn works_schema() -> (Schema, [Field; 16]) {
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
    let work_id = builder.add_text_field("work_id", STRING | FAST);
    let title = builder.add_text_field("title", names() | STORED);
    let other_titles = builder.add_text_field("other_titles", names());
    let authors = builder.add_text_field("authors", names());
    let narrators = builder.add_text_field("narrators", names());
    let series = builder.add_text_field("series", names());
    let publishers = builder.add_text_field("publishers", names());
    let genres = builder.add_text_field("genres", names());
    let subjects = builder.add_text_field("subjects", names());
    let languages = builder.add_text_field("languages", whole());
    let media = builder.add_text_field("media", whole());
    let positions = builder.add_text_field("positions", whole());
    let identifiers = builder.add_text_field("identifiers", whole());
    let whole_titles = builder.add_text_field("whole_titles", whole());
    // Counts but no positions: a text is never searched for a phrase, and
    // positions would take most of the field's space.
    let counted = |tokenizer| {
        TextOptions::default().set_indexing_options(
            TextFieldIndexing::default()
                .set_tokenizer(tokenizer)
                .set_index_option(IndexRecordOption::WithFreqs),
        )
    };
    let text = builder.add_text_field("text", counted(TEXT_TOKENIZER));
    let spoken = builder.add_text_field("spoken", counted(SPOKEN_TOKENIZER));
    (
        builder.build(),
        [
            work_id,
            title,
            other_titles,
            authors,
            narrators,
            series,
            publishers,
            genres,
            subjects,
            languages,
            media,
            positions,
            identifiers,
            whole_titles,
            text,
            spoken,
        ],
    )
}

/// Maps any displayable error to [`SearchError::Index`].
fn index_error(err: impl std::fmt::Display) -> SearchError {
    SearchError::Index(err.to_string())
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
    /// Work id, also as a column; refreshes delete by it.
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
        index.tokenizers().register(TEXT_TOKENIZER, TextTokenizer);
        index
            .tokenizers()
            .register(SPOKEN_TOKENIZER, SpokenTokenizer);
        let (
            _,
            [work_id, title, other_titles, authors, narrators, series, publishers, genres, subjects, languages, media, positions, identifiers, whole_titles, text, spoken],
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
                publishers,
                genres,
                subjects,
                languages,
                media,
                positions,
                identifiers,
                whole_titles,
                text,
                spoken,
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
            fields.publishers => work.publishers.join("\n"),
            fields.genres => work.genres.join("\n"),
            fields.subjects => work.subjects.join("\n"),
        );
        for language in &work.languages {
            document.add_text(fields.languages, language_key(language));
        }
        for medium in &work.media {
            document.add_text(fields.media, metadata_key(medium));
        }
        for position in &work.positions {
            document.add_text(fields.positions, metadata_key(position));
        }
        let mut folder = Folder::new();
        for id in &work.identifiers {
            document.add_text(fields.identifiers, folder.code(id));
        }
        for title in std::iter::once(&work.title).chain(&work.other_titles) {
            document.add_text(fields.whole_titles, folder.name_key(title));
        }
        // The names are part of the text: "weir astronaut" asks for a book
        // by one word of its author and one of its description.
        let names = std::iter::once(&work.title)
            .chain(&work.other_titles)
            .chain(&work.authors)
            .chain(&work.narrators)
            .chain(&work.series)
            .chain(&work.publishers)
            .chain(&work.genres)
            .chain(&work.subjects)
            .chain(&work.languages)
            .chain(&work.media)
            .chain(&work.positions);
        for text in names.chain(&work.description) {
            document.add_text(fields.text, text);
        }
        if !work.spoken.is_empty() {
            document.add_text(fields.spoken, spoken_value(work.spoken.iter()));
        }
        writer.add_document(document).map_err(index_error)?;
        Ok(())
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
                self.scores(searcher, query.as_ref(), usize::MAX)?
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
        let all = usize::try_from(searcher.num_docs()).unwrap_or(usize::MAX);
        let in_text = match text.meaning.as_deref() {
            Some(asked) => Matcher::new(searcher, self.fields).text(asked)?,
            None => None,
        };
        Ok(WordRanking {
            matches: self.scores(searcher, query.as_ref(), all)?,
            every_word: strictness == Strictness::EveryWord,
            in_text: match in_text {
                Some(query) => self.scores(searcher, query.as_ref(), all.min(MAX_TEXT_MATCHES))?,
                None => Vec::new(),
            },
            allowed,
        })
    }

    /// The best `most` matches of `query` with their scores, best first.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the index cannot be read.
    fn scores(
        &self,
        searcher: &tantivy::Searcher,
        query: &dyn Query,
        most: usize,
    ) -> Result<Vec<WordMatch>> {
        let all = usize::try_from(searcher.num_docs()).unwrap_or(usize::MAX);
        let docs = searcher
            .search(
                query,
                &TopDocs::with_limit(most.min(all).max(1)).order_by_score(),
            )
            .map_err(index_error)?;
        let mut segments: BTreeMap<u32, Vec<(DocId, f32)>> = BTreeMap::new();
        for (score, address) in docs {
            segments
                .entry(address.segment_ord)
                .or_default()
                .push((address.doc_id, score));
        }
        let mut found = Vec::new();
        for (segment, docs) in segments {
            self.read_ids(searcher.segment_reader(segment), &docs, &mut found)?;
        }
        found.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.work_id.cmp(&b.work_id))
        });
        Ok(found)
    }

    /// Appends the work and score of each of `docs`, all of one segment, to
    /// `found`, in no particular order.
    ///
    /// The ids come from the segment's column of them, read once through:
    /// a broad word finds much of the library, and opening a stored document
    /// for each would cost more than the search itself.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the column cannot be read.
    fn read_ids(
        &self,
        segment: &SegmentReader,
        docs: &[(DocId, f32)],
        found: &mut Vec<WordMatch>,
    ) -> Result<()> {
        let missing = || SearchError::Index("missing work id".into());
        let name = segment.schema().get_field_name(self.work_id);
        let ids = segment
            .fast_fields()
            .str(name)
            .map_err(index_error)?
            .ok_or_else(missing)?;
        let mut places = Vec::with_capacity(docs.len());
        for (doc, score) in docs {
            places.push((ids.term_ords(*doc).next().ok_or_else(missing)?, *score));
        }
        places.sort_by_key(|(place, _)| *place);
        let (places, scores): (Vec<_>, Vec<_>) = places.into_iter().unzip();
        let mut scores = scores.into_iter();
        let read_all = ids
            .dictionary()
            .sorted_ords_to_term_cb(&places, |id| {
                if let (Ok(id), Some(score)) = (std::str::from_utf8(id), scores.next()) {
                    found.push(WordMatch {
                        work_id: id.to_owned(),
                        score,
                    });
                }
            })
            .map_err(index_error)?;
        if read_all && scores.next().is_none() {
            Ok(())
        } else {
            Err(missing())
        }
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
    /// first, in the order a search shows when no embedding model answers
    /// ([`blend`] without a meaning); a `limit` of 0 returns every match.
    /// Blocking.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the index cannot be read.
    pub fn search(&self, raw_query: &str, limit: usize) -> Result<Vec<WorkHit>> {
        let searcher = self.searcher()?;
        let words = self.ranking_in(&searcher, &SearchText::parse(raw_query))?;
        let mut found = blend(&words, &[]);
        if limit > 0 {
            found.truncate(limit);
        }
        found
            .into_iter()
            .map(|WordMatch { work_id, score }| {
                Ok(WorkHit {
                    title: self.title_of(&searcher, &work_id)?,
                    work_id,
                    score,
                })
            })
            .collect()
    }

    /// The indexed title of a work, empty when the index does not hold it.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the index cannot be read.
    fn title_of(&self, searcher: &tantivy::Searcher, work_id: &str) -> Result<String> {
        let is_it = TermQuery::new(
            Term::from_field_text(self.work_id, work_id),
            IndexRecordOption::Basic,
        );
        let found = searcher
            .search(&is_it, &TopDocs::with_limit(1).order_by_score())
            .map_err(index_error)?;
        let Some((_, address)) = found.first() else {
            return Ok(String::new());
        };
        let document: TantivyDocument = searcher.doc(*address).map_err(index_error)?;
        Ok(document
            .get_first(self.fields.title)
            .and_then(|title| title.as_str())
            .unwrap_or_default()
            .to_owned())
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
        index
            .search(q, 0)
            .unwrap()
            .into_iter()
            .map(|hit| hit.work_id)
            .collect()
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
        assert_eq!(ids(&index, "tolkien OR herbert").len(), 2);
        index.mark_incomplete().unwrap();
        index.mark_incomplete().unwrap();
        assert!(!WorkSearchIndex::is_complete(dir.path()));
    }

    #[tokio::test]
    async fn a_rebuild_finds_every_series_position_on_a_structured_listing() {
        let (library, _) = library_with(&[]).await;
        let mut book = NewBook::minimal("B0SERIES", "acct", "us", "Three tales");
        book.series = Some("First Series".into());
        book.series_index = Some("1".into());
        let mut listing = bookclerk_library::listing_from_book(&book).unwrap();
        // The flat listing and the page row can each show just one series.
        // Three distinct positions exercise the rest regardless of id order.
        let series = [
            ("First Series", "1"),
            ("Second Series", "2"),
            ("Third Series", "3"),
        ];
        for (name, position) in series.into_iter().skip(1) {
            let mut other = book.clone();
            other.series = Some(name.into());
            other.series_index = Some(position.into());
            listing
                .series
                .extend(bookclerk_library::listing_from_book(&other).unwrap().series);
        }
        let mut title = bookclerk_library::ScannedTitle::from(book);
        title.listing = Some(listing);
        let saved = library.upsert_scanned_title(&title).await.unwrap();
        let work = library
            .work_of_holding(&saved.holding_id)
            .await
            .unwrap()
            .unwrap();
        let document = library
            .work_search_document(&work)
            .await
            .unwrap()
            .1
            .unwrap();
        assert_eq!(document.positions, ["1", "2", "3"], "{document:?}");
        assert!(document.series.iter().any(|s| s == "Second"));
        let dir = tempfile::tempdir().unwrap();
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        assert_eq!(index.rebuild(&library).await.unwrap(), 1);
        for (name, position) in series {
            let query = format!(r#"series:"{name}" position:{position}"#);
            assert_eq!(ids(&index, &query), std::slice::from_ref(&work), "{query}");
        }
        assert_eq!(
            ids(&index, r#"title:three -series:"Second Series""#),
            [work]
        );
        assert!(ids(&index, "position:4").is_empty());
    }

    #[tokio::test]
    async fn an_enriched_expression_supplies_a_language_the_listing_lacks() {
        let (library, _) = library_with(&[]).await;
        let saved = library
            .upsert_book(&NewBook::minimal("B0DUNE", "acct", "us", "Dune"))
            .await
            .unwrap();
        let work = library
            .work_of_holding(&saved.holding_id)
            .await
            .unwrap()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        assert_eq!(index.rebuild(&library).await.unwrap(), 1);
        assert!(ids(&index, "language:English").is_empty());
        let fill = bookclerk_library::EditionEnrichment {
            language: Some("eng".into()),
            source: "catalog".into(),
            confidence: 1.0,
            ..Default::default()
        };
        assert!(library
            .enrich_edition(&saved.edition_id, &fill)
            .await
            .unwrap());
        index
            .refresh_works(&library, std::slice::from_ref(&work))
            .await
            .unwrap();
        assert_eq!(ids(&index, "language:English"), [work]);
        assert!(ids(&index, "language:French").is_empty());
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
        let searchable = WorkSearchIndex::open_for_search(dir.path()).unwrap();
        assert_eq!(
            ids(&searchable, "dune"),
            works,
            "searchable while a rebuild is due"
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

    /// A work of a title, an author and a description.
    fn described(title: &str, author: &str, description: &str) -> WorkSearchDoc {
        WorkSearchDoc {
            work_id: title.to_lowercase(),
            title: title.into(),
            authors: vec![author.into()],
            description: Some(description.into()),
            ..WorkSearchDoc::default()
        }
    }

    #[test]
    fn an_identifier_leads_even_when_a_title_is_the_same_text() {
        let dir = tempfile::tempdir().unwrap();
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        let mut dune = described("Dune", "Frank Herbert", "");
        dune.identifiers.push("9780441172719".into());
        index
            .replace_with(&[described("9780441172719", "Ann", ""), dune])
            .unwrap();
        assert_eq!(
            index.search("978-0-441-17271-9", 10).unwrap()[0].title,
            "Dune"
        );
    }

    #[test]
    fn filters_compare_complete_positions_and_language_codes() {
        let dir = tempfile::tempdir().unwrap();
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        let mut book = described("Voyage", "Ann", "");
        book.positions = vec![" 1.5 ".into(), "123".into(), "Part A-2".into()];
        book.languages = vec!["tlh".into(), "English".into()];
        index.replace_with(&[book]).unwrap();

        for filter in [
            "position:1",
            "position:5",
            "position:12",
            "position:1-5",
            "position:part",
            "language:tl",
        ] {
            assert!(ids(&index, filter).is_empty(), "{filter}");
            assert_eq!(
                ids(&index, &format!("voyage -{filter}")),
                ["voyage"],
                "{filter}"
            );
        }
        for filter in [
            "position:1.5",
            "position:123",
            r#"position:"part a-2""#,
            "language:tlh",
            "language:en-US",
        ] {
            assert_eq!(ids(&index, filter), ["voyage"], "{filter}");
            assert!(
                ids(&index, &format!("voyage -{filter}")).is_empty(),
                "{filter}"
            );
        }
    }

    #[test]
    fn a_bare_language_word_keeps_its_spelling_in_titles_and_identifiers() {
        let dir = tempfile::tempdir().unwrap();
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        let mut spoken = described("Voyage", "Ann", "");
        spoken.languages.push("en".into());
        let mut other = described("En Route", "Ann", "");
        other.identifiers.push("en".into());
        index
            .replace_with(&[spoken, other, described("English Garden", "Ann", "")])
            .unwrap();
        let mut found = ids(&index, "English");
        found.sort();
        assert_eq!(found, ["english garden", "voyage"]);
        assert_eq!(ids(&index, "title:route -English"), ["en route"]);
        assert_eq!(ids(&index, "title:English"), ["english garden"]);
        assert_eq!(ids(&index, "language:English"), ["voyage"]);
    }

    #[test]
    fn library_and_catalog_find_the_same_works_by_name_and_public_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        let mut dune = described("Dune", "Frank Herbert", "a desert planet");
        dune.identifiers.push("9780441172719".into());
        dune.subjects.push("Ecology".into());
        dune.genres.push("Science fiction".into());
        dune.languages.push("eng".into());
        dune.positions.push("1.5".into());
        let mut eye = described("The Eye of the World", "Robert Jordan", "");
        eye.narrators.push("Michael Kramer".into());
        eye.series.push("The Wheel of Time".into());
        eye.positions.push("1".into());
        eye.publishers.push("Orbit".into());
        eye.media.push("audio".into());
        let mut hobbit = described("The Hobbit", "J.R.R. Tolkien", "");
        hobbit.genres.push("Fantasy".into());
        hobbit.positions.push("123".into());
        index
            .replace_with(&[
                dune,
                eye,
                hobbit,
                described("Small Gods", "Terry Pratchett", ""),
                described("Small Town Gods", "Ann", ""),
                described("Fantasy Abridged", "Ann", ""),
                described("Foundation", "Isaac Asimov", ""),
                described("Dragons", "Ann", ""),
                described("Les Misérables", "Victor Hugo", ""),
                described("東京旅行", "Ann", ""),
                described("旅程の終わり", "Ann", ""),
                described("Spider-Man", "Ann", ""),
                described("L'Étranger", "Camus", ""),
            ])
            .unwrap();
        for line in include_str!("../../../tools/catalog/corpus/book_query/shared.tsv").lines() {
            let (query, expected) = line.split_once('\t').unwrap();
            let mut titles: Vec<_> = index
                .search(query, 10)
                .unwrap()
                .into_iter()
                .map(|hit| hit.title)
                .collect();
            titles.sort();
            assert_eq!(
                titles.join("|"),
                if expected == "-" { "" } else { expected },
                "{query}"
            );
        }
    }

    /// An index of a few described books.
    fn described_index(dir: &Path) -> WorkSearchIndex {
        let index = WorkSearchIndex::open(dir).unwrap();
        index
            .replace_with(&[
                described(
                    "The Time Machine",
                    "H. G. Wells",
                    "A Victorian scientist travels to the far future and meets the \
                     gentle Eloi and the Morlocks who live underground.",
                ),
                described(
                    "The Warlock",
                    "Michael Scott",
                    "Two teenagers learn magic while an island of monsters waits to \
                     be loosed on a city by the bay.",
                ),
                described(
                    "The Island",
                    "Victoria Hislop",
                    "A young woman learns why her family left a leper colony off Crete.",
                ),
            ])
            .unwrap();
        index
    }

    #[test]
    fn even_a_strong_meaning_must_pass_the_conditions_of_a_long_description() {
        let dir = tempfile::tempdir().unwrap();
        let index = described_index(dir.path());
        let prose = "A mystery on a far away planet ".repeat(5);
        let hits = ["the warlock", "the island"].map(|title| crate::MeaningMatch {
            work_id: title.into(),
            standing: 8.0,
        });
        for (query, expected) in [
            (format!("author:Scott {prose}"), "the warlock"),
            (format!("{prose}-author:Scott"), "the island"),
            (format!("{prose}NOT warlock"), "the island"),
        ] {
            let text = SearchText::parse(&query);
            assert_eq!(text.meaning.as_deref(), Some(prose.trim()));
            let found = blend(&index.ranking(&text).unwrap(), &hits);
            assert_eq!(found.len(), 1, "{query}");
            assert_eq!(found[0].work_id, expected, "{query}");
        }
    }

    #[test]
    fn a_book_is_found_by_what_its_description_says() {
        let dir = tempfile::tempdir().unwrap();
        let index = described_index(dir.path());
        for (typed, wanted) in [
            // A word only a description holds is no misspelt name.
            ("morlocks", "the time machine"),
            (
                "victorian scientist travelling to the future",
                "the time machine",
            ),
            // One word of the author, one of the description.
            ("wells underground", "the time machine"),
            ("family secret of a leper colony", "the island"),
        ] {
            assert_eq!(ids(&index, typed)[0], wanted, "{typed}");
        }
        assert_eq!(
            ids(&index, "the island")[0],
            "the island",
            "a title leads a description that says it"
        );
        // Only a name leaves a book out: a description that says the word
        // in passing does not.
        assert_eq!(ids(&index, "learn magic -monsters")[0], "the warlock");
        assert!(!ids(&index, "learn magic -warlock").contains(&"the warlock".into()));
        assert!(ids(&index, "title:morlocks").is_empty());
    }

    #[test]
    fn a_text_scores_the_share_of_the_query_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let index = described_index(dir.path());
        let read = |q: &str| index.ranking(&SearchText::parse(q)).unwrap().in_text;
        let known = read("morlocks eloi");
        assert_eq!(known.len(), 1);
        assert!((0.3..1.0).contains(&known[0].score), "{known:?}");
        // Words no book holds are part of the query all the same.
        let strange = read("morlocks eloi quetzal zeppelin");
        assert!(strange[0].score < known[0].score, "{strange:?}");
        assert!(read("quetzal zeppelin").is_empty());
        assert!(read("author:wells").is_empty(), "asks for names only");
        assert!(read("morlocks OR eloi").is_empty());
        // Hundreds of words cost no more than the rarest few.
        let long = format!("morlocks {}", "the city by the bay waits ".repeat(200));
        assert_eq!(read(&long)[0].work_id, "the warlock");
    }

    #[test]
    fn a_share_stays_a_share_while_deleted_documents_wait_for_a_merge() {
        let dir = tempfile::tempdir().unwrap();
        let index = described_index(dir.path());
        let mut writer: IndexWriter = index
            .index
            .writer_with_num_threads(1, REFRESH_WRITER_HEAP)
            .unwrap();
        writer.set_merge_policy(Box::new(tantivy::indexer::NoMergePolicy));
        for _ in 0..12 {
            writer.delete_term(Term::from_field_text(index.work_id, "the warlock"));
            let again = described(
                "The Warlock",
                "Michael Scott",
                "Magic in a city by the bay.",
            );
            index.add(&mut writer, &again).unwrap();
            writer.commit().unwrap();
        }
        drop(writer);
        let found = index.ranking(&SearchText::parse("morlocks eloi")).unwrap();
        assert_eq!(found.in_text.len(), 1);
        assert!((0.3..1.0).contains(&found.in_text[0].score), "{found:?}");
    }

    /// `work` with a recording that says `spoken`.
    fn heard(mut work: WorkSearchDoc, spoken: &str) -> WorkSearchDoc {
        work.spoken.add_text(spoken);
        work
    }

    #[test]
    fn a_book_is_found_by_what_is_said_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        let story = "The harpooner and his captain hunt a whale across the ocean.";
        let undescribed = WorkSearchDoc {
            description: None,
            ..described("Told Aloud", "A. Reader", "")
        };
        let mut works = vec![
            heard(
                undescribed,
                "the harpooner threw at the whale and the harpooner fell",
            ),
            described("Printed", "B. Writer", story),
            heard(
                described("Both", "B. Writer", story),
                "the captain and the harpooner",
            ),
        ];
        // Books that say none of it, so its words are rare.
        for n in 0..20 {
            works.push(heard(
                described(&format!("Other {n}"), "C. Other", "A garden in the spring."),
                "the roses and the garden wall",
            ));
        }
        index.replace_with(&works).unwrap();
        let read = |q: &str| {
            let found = index.ranking(&SearchText::parse(q)).unwrap().in_text;
            let share = |id: &str| {
                found
                    .iter()
                    .find(|found| found.work_id == id)
                    .map_or(0.0, |found| found.score)
            };
            assert!(found.iter().all(|found| found.score < 1.0), "{found:?}");
            [share("told aloud"), share("printed"), share("both")]
        };
        let [told, printed, both] = read("harpooner hunting whales");
        // What is only said counts, and less than what a description says.
        assert!(told > 0.05, "{told}");
        assert!(printed > told, "{printed} {told}");
        // A word in both places counts once.
        assert!((both - printed).abs() < 1e-6, "{both} {printed}");
        let [told, printed, both] = read("harpooner fell");
        assert!(told > 0.0 && (both - printed).abs() < 1e-6);
    }

    #[test]
    fn a_word_is_as_rare_as_the_books_that_hold_it_anywhere() {
        let dir = tempfile::tempdir().unwrap();
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        // 32 words that ten books describe and ten others say, and one that
        // eleven describe: more than either ten, fewer than the twenty.
        let common: Vec<String> = (b'a'..=b'z')
            .chain(b'a'..=b'f')
            .enumerate()
            .map(|(n, letter)| {
                format!(
                    "{0}{0}{1}k",
                    char::from(letter),
                    if n < 26 { "o" } else { "u" }
                )
            })
            .collect();
        let common = common.join(" ");
        let mut works: Vec<_> = (0..11)
            .map(|n| described(&format!("Rare {n}"), "A. Writer", "zyzzyva"))
            .collect();
        for n in 0..10 {
            works.push(described(&format!("Told {n}"), "B. Writer", &common));
            works.push(heard(
                described(&format!("Said {n}"), "B. Writer", ""),
                &common,
            ));
        }
        index.replace_with(&works).unwrap();
        let read = |asked: &str| index.ranking(&SearchText::parse(asked)).unwrap().in_text;
        assert_eq!(read(&common).len(), 20);
        let found = read(&format!("{common} zyzzyva"));
        assert!(found.iter().any(|found| found.work_id == "rare 0"));

        // Copies of a book not merged away yet count alike for a word in one
        // place and for one in both.
        let dir = tempfile::tempdir().unwrap();
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        let both = heard(
            described("Both", "A. Writer", "harpooner lantern"),
            "harpooner",
        );
        let other = described("Other", "B. Writer", "garden");
        index.replace_with(&[both.clone(), other]).unwrap();
        let mut writer: IndexWriter = index
            .index
            .writer_with_num_threads(1, REFRESH_WRITER_HEAP)
            .unwrap();
        writer.set_merge_policy(Box::new(tantivy::indexer::NoMergePolicy));
        for _ in 0..3 {
            writer.delete_term(Term::from_field_text(index.work_id, "both"));
            index.add(&mut writer, &both).unwrap();
            writer.commit().unwrap();
        }
        drop(writer);
        let share = |asked: &str| {
            index
                .ranking(&SearchText::parse(asked))
                .unwrap()
                .in_text
                .iter()
                .find(|found| found.work_id == "both")
                .map_or(0.0, |found| found.score)
        };
        let (one, two) = (share("lantern garden"), share("harpooner garden"));
        assert!(one > 0.0 && (one - two).abs() < 1e-6, "{one} {two}");
    }

    #[test]
    fn initials_and_numbers_said_in_a_book_are_found_as_they_are_typed() {
        let dir = tempfile::tempdir().unwrap();
        let index = WorkSearchIndex::open(dir.path()).unwrap();
        let said = "He read J.  R. R. Tolkien to the U.S. Navy for 2,000 days, or 3.5 years.";
        index
            .replace_with(&[
                heard(described("Told", "A. Reader", ""), said),
                described("Printed", "B. Writer", said),
            ])
            .unwrap();
        for asked in [
            "J.R.R. Tolkien",
            "jrr",
            "U.S. Navy",
            "2,000 days",
            "2000 days",
            "3.5 years",
            "J.  R. R. Tolkien",
        ] {
            let found = index.ranking(&SearchText::parse(asked)).unwrap().in_text;
            assert_eq!(found.len(), 2, "{asked}");
        }
    }
}
