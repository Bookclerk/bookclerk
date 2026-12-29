//! Fill library metadata gaps from the deployed metadata providers.
//!
//! The Open Library plugin is the usual provider here: a held edition with
//! an ISBN is looked up by ISBN, and one without is searched by title and
//! author. The answer fills what the edition lacks: its work's description,
//! subjects and cover, its expression's language and its own cover, plus
//! the ids the record gives its work. An id another work of the library
//! already has joins the two (see
//! [`LibraryStore::add_work_identifier`]), which is how a translation comes
//! to stand under the book it translates. Lookups are low-volume: each run asks at most
//! [`MetadataEnrichOptions::max_requests`] times and pauses between asks, as
//! Open Library's API guidelines ask (bulk data comes from their dumps).
//!
//! The edition is marked enriched only after the rest is written, so a
//! write that fails leaves it unmarked and the next run tries again.
//!
//! An ask that leaves gaps open (no record matched, or the record filled
//! only some) is recorded as an attempt, and the edition is not asked again
//! until [`MetadataEnrichOptions::retry_after`] passes. So titles that never
//! match do not spend each run's requests ahead of titles that would, and a
//! partly filled title is asked again later for the rest. After
//! an ask a provider failed the wait is shorter, and one every provider
//! failed is not recorded, so the next run asks again.

use std::collections::HashSet;
use std::time::Duration;

use bookclerk_enrich::{
    isbn_identifier, normalize_isbn, MetadataAnswer, MetadataProviders, ProvidedRecord,
};
use bookclerk_library::{EditionEnrichment, EnrichAttemptOutcome, EnrichCandidate, LibraryStore};
use bookclerk_plugin_sdk::genre_labels::genre_labels_text;
use bookclerk_plugin_sdk::{
    IdentifierScheme, MetadataLookupParams, MetadataRecord, MetadataSearchParams,
};
use tokio::time::sleep;

use crate::enrich_attempts::EnrichAttempts;
use crate::error::Result;

/// Default pause between provider asks (~2.5 per second, under Open Library's
/// identified cap).
pub(crate) const DEFAULT_MIN_INTERVAL: Duration = Duration::from_millis(400);
/// Default cap on provider asks in one run.
pub const DEFAULT_MAX_REQUESTS_PER_RUN: usize = 25;
/// Most search hits asked for when a title has no ISBN.
const SEARCH_LIMIT: u32 = 5;
/// `enrich_source` prefix marking a title filled by a metadata provider; the
/// provider's plugin key follows it.
pub const METADATA_ENRICH_SOURCE_PREFIX: &str = "metadata:";
/// The enricher name gap-fill attempts are recorded under
/// (`edition_enrich_attempts.enricher`), before the
/// providers asked are added.
pub const METADATA_ENRICHER: &str = "metadata";
/// Default wait before an edition whose last ask left gaps open is asked
/// again (30 days).
pub const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Confidence recorded for a provider fill (an ISBN or title match, not scored).
const PROVIDER_CONFIDENCE: f64 = 0.7;

/// Pacing for one enrichment run.
#[derive(Debug, Clone)]
pub struct MetadataEnrichOptions {
    /// Pause before each provider ask.
    pub min_interval: Duration,
    /// Most provider asks in one run; titles past the cap wait for the next run.
    pub max_requests: usize,
    /// How long an edition whose last ask left gaps open waits before it
    /// is asked again.
    pub retry_after: Duration,
}

impl Default for MetadataEnrichOptions {
    fn default() -> Self {
        Self {
            min_interval: DEFAULT_MIN_INTERVAL,
            max_requests: DEFAULT_MAX_REQUESTS_PER_RUN,
            retry_after: DEFAULT_RETRY_AFTER,
        }
    }
}

/// Which of an edition's catalog fields are empty.
#[derive(Debug, Clone, Copy)]
struct Gaps {
    /// No subjects.
    subjects: bool,
    /// No description.
    description: bool,
    /// No cover URL.
    cover: bool,
    /// No language.
    language: bool,
}

impl Gaps {
    /// The empty fields of `edition`.
    fn of(edition: &EnrichCandidate) -> Self {
        let blank = |v: &Option<String>| v.as_deref().unwrap_or("").trim().is_empty();
        Self {
            subjects: blank(&edition.subjects),
            description: blank(&edition.description),
            cover: blank(&edition.cover_url),
            language: blank(&edition.language),
        }
    }

    /// True when any field is empty.
    fn any(self) -> bool {
        self.subjects || self.description || self.cover || self.language
    }

    /// The gaps left once `filled` were filled.
    fn without(self, filled: Self) -> Self {
        Self {
            subjects: self.subjects && !filled.subjects,
            description: self.description && !filled.description,
            cover: self.cover && !filled.cover,
            language: self.language && !filled.language,
        }
    }

    /// True when `record` has a non-blank value for at least one gap.
    fn filled_by(self, record: &MetadataRecord) -> bool {
        let has =
            |gap: bool, value: Option<&String>| gap && value.is_some_and(|v| !v.trim().is_empty());
        has(self.subjects, genre_labels_text(&record.genres).as_ref())
            || has(self.description, record.description.as_ref())
            || has(self.cover, record.cover_url.as_ref())
            || has(self.language, record.language.as_ref())
    }
}

/// Editions read per library page while looking for gaps to fill.
#[cfg(not(test))]
const ENRICH_PAGE: u64 = 200;

/// Editions read per library page in tests, small so the tests' few
/// editions span several pages.
#[cfg(test)]
const ENRICH_PAGE: u64 = 2;

/// Fills missing description, subjects, cover and language from the
/// deployed metadata providers.
///
/// Walks the held editions with gaps, skipping those whose last ask left
/// gaps open less than [`MetadataEnrichOptions::retry_after`] ago. With no
/// provider deployed nothing is asked.
///
/// # Arguments
///
/// * `library` - Library store read and written.
/// * `providers` - Deployed metadata providers.
/// * `opts` - Pacing for this run.
///
/// # Returns
///
/// The number of editions filled.
///
/// # Errors
///
/// Returns an error when a library read or write fails.
pub async fn enrich_books_from_metadata(
    library: &LibraryStore,
    providers: &dyn MetadataProviders,
    opts: &MetadataEnrichOptions,
) -> Result<usize> {
    let mut enriched = 0usize;
    let mut requests = 0usize;
    if providers.provider_keys().is_empty() {
        return Ok(0);
    }
    let attempts = gap_attempts(providers, opts.retry_after);

    // The library is read a page at a time, and reading stops once the
    // run's request cap is spent.
    let mut after: Option<String> = None;
    'pages: loop {
        // A spent budget reads no further page, even when the editions left
        // would not have needed a request.
        if requests >= opts.max_requests {
            break;
        }
        let page = library
            .enrich_candidates_page(after.as_deref(), ENRICH_PAGE)
            .await?;
        let with_gaps: Vec<String> = page
            .candidates
            .iter()
            .filter(|book| wants_fill(book))
            .map(|book| book.edition_id.clone())
            .collect();
        let tried = attempts.waiting(library, &with_gaps).await?;
        for book in page.candidates {
            if !wants_fill(&book) || tried.contains(&book.edition_id) {
                continue;
            }
            if requests >= opts.max_requests {
                tracing::info!(
                    requests,
                    max = opts.max_requests,
                    "metadata enrichment capped for this run"
                );
                break 'pages;
            }
            sleep(opts.min_interval).await;
            requests += 1;
            match fill_edition(library, providers, &book, &attempts).await? {
                GapFill::Filled { pause } => {
                    enriched += 1;
                    if pause.is_some() {
                        break 'pages;
                    }
                }
                GapFill::Unfilled | GapFill::Unanswered | GapFill::Superseded => {}
                // The next run goes on with this edition.
                GapFill::Paused(_) => break 'pages,
            }
        }
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }

    Ok(enriched)
}

/// Default wait before an edition is asked about again when the last ask
/// left gaps open and some provider failed (7 days).
const UNSETTLED_RETRY_AFTER: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The gap-fill attempts of `providers`, retried after `retry_after`.
pub(crate) fn gap_attempts(
    providers: &dyn MetadataProviders,
    retry_after: Duration,
) -> EnrichAttempts {
    EnrichAttempts::new(
        METADATA_ENRICHER,
        providers,
        retry_after,
        UNSETTLED_RETRY_AFTER,
    )
}

/// The normalized ISBN of `book`, when it has one.
fn isbn_of(book: &EnrichCandidate) -> Option<String> {
    book.isbn
        .as_deref()
        .map(normalize_isbn)
        .filter(|isbn| !isbn.is_empty())
}

/// Whether `book` lacks a detail a provider may fill, and has an ISBN, or a
/// title and an author, to ask by. A title alone would take the details of
/// any book that shares it.
pub(crate) fn wants_fill(book: &EnrichCandidate) -> bool {
    let named =
        !book.title.trim().is_empty() && book.authors.as_deref().and_then(primary_author).is_some();
    Gaps::of(book).any() && (isbn_of(book).is_some() || named)
}

/// How asking the providers about one edition's gaps ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GapFill {
    /// A record filled at least one gap.
    Filled {
        /// Set when gaps stay open and a provider that might fill them asked
        /// to be left alone for this long.
        pause: Option<Duration>,
    },
    /// A provider answered, and no record filled a gap.
    Unfilled,
    /// Every provider failed.
    Unanswered,
    /// The library came to vouch for the work after outside word led the
    /// search, so the next run asks again, by what the library says.
    Superseded,
    /// No record filled a gap, and a provider that might have had one asked
    /// to be left alone for this long.
    Paused(Duration),
}

/// Asks the deployed metadata providers about one edition and fills what
/// it lacks.
///
/// An ask that leaves gaps open is recorded, so the edition waits for its
/// retry: a shorter wait when some provider failed, which might have had the
/// record, and none when every provider did. Nothing is recorded while a
/// provider asks to be called less often.
///
/// # Arguments
///
/// * `library` - Library store written.
/// * `providers` - Deployed metadata providers.
/// * `book` - The edition, one [`wants_fill`] accepts.
/// * `attempts` - Where an ask that leaves gaps open is recorded.
///
/// # Errors
///
/// Returns an error when a library write fails.
pub(crate) async fn fill_edition(
    library: &LibraryStore,
    providers: &dyn MetadataProviders,
    book: &EnrichCandidate,
    attempts: &EnrichAttempts,
) -> Result<GapFill> {
    let gaps = Gaps::of(book);
    let (answer, matched) = match isbn_of(book) {
        Some(isbn) => {
            let answer = providers
                .lookup(&MetadataLookupParams {
                    identifiers: vec![isbn_identifier(&isbn)],
                    marketplace: None,
                    limit: Some(1),
                    credential: Default::default(),
                })
                .await;
            let matched = answer
                .records
                .iter()
                .find(|provided| gaps.filled_by(&provided.record))
                .cloned();
            (answer, matched)
        }
        None => {
            let answer = providers
                .search(&MetadataSearchParams {
                    title: book.title.trim().to_string(),
                    author: book
                        .authors
                        .as_deref()
                        .and_then(primary_author)
                        .map(str::to_string),
                    language: None,
                    marketplace: None,
                    limit: Some(SEARCH_LIMIT),
                    credential: Default::default(),
                })
                .await;
            let matched = first_title_match(&answer, book, gaps);
            (answer, matched)
        }
    };
    for failure in &answer.failures {
        tracing::debug!(
            edition_id = %book.edition_id,
            provider = %failure.provider,
            error = %failure.message,
            "metadata provider failed for this edition"
        );
    }
    let pause = answer.failures.iter().filter_map(|f| f.retry_after).max();
    // A search outside word led says nothing of a work the library vouches
    // for by now.
    let applied = if library.superseded(book).await? {
        Applied::Superseded
    } else {
        match &matched {
            Some(matched) => apply_record(library, book, gaps, matched).await?,
            None => Applied::Nothing,
        }
    };
    let filled = match applied {
        Applied::Superseded => {
            return Ok(pause.map_or(GapFill::Superseded, GapFill::Paused));
        }
        Applied::Filled(filled) => Some(filled),
        Applied::Nothing => None,
    };
    if filled.is_some() {
        tracing::info!(
            edition_id = %book.edition_id,
            title = %book.title,
            provider = matched.as_ref().map_or("", |m| m.provider.as_str()),
            "filled edition metadata from a metadata provider"
        );
    }
    let outcome = match filled {
        Some(filled) => gaps
            .without(filled)
            .any()
            .then_some(EnrichAttemptOutcome::Partial),
        None => Some(EnrichAttemptOutcome::Unmatched),
    };
    let answered = answer.failures.len() < providers.provider_keys().len();
    let open = outcome.is_some();
    if let Some(outcome) = outcome.filter(|_| answered && pause.is_none()) {
        let settled = answer.failures.is_empty();
        attempts
            .record(library, &book.edition_id, settled, outcome)
            .await?;
    }
    Ok(if filled.is_some() {
        GapFill::Filled {
            pause: pause.filter(|_| open),
        }
    } else if let Some(pause) = pause {
        GapFill::Paused(pause)
    } else if answered {
        GapFill::Unfilled
    } else {
        GapFill::Unanswered
    })
}

/// The first search hit with the same title as `book`, once both are
/// normalized, and one of its authors, that fills one of `gaps`.
///
/// Titles must be equal, not merely overlap: `Foundation` must not take the
/// blurb, cover and work id of `Foundation and Empire`. Different books share
/// a title, so an author must match too: a record that credits none proves
/// nothing and is left alone.
fn first_title_match(
    answer: &MetadataAnswer,
    book: &EnrichCandidate,
    gaps: Gaps,
) -> Option<ProvidedRecord> {
    let wanted = normalized_title(&book.title);
    if wanted.is_empty() {
        return None;
    }
    answer
        .records
        .iter()
        .find(|provided| {
            normalized_title(&provided.record.title) == wanted
                && shares_an_author(book, &provided.record)
                && gaps.filled_by(&provided.record)
        })
        .cloned()
}

/// Whether `record` credits one of `book`'s authors.
fn shares_an_author(book: &EnrichCandidate, record: &MetadataRecord) -> bool {
    let ours: HashSet<_> = if book.credited_authors.is_empty() {
        author_keys(book.authors.as_deref().unwrap_or_default())
    } else {
        // One by one: joined, `Dan Piepenbring, Prince` reads as one name.
        let names = book.credited_authors.iter();
        names.flat_map(|name| author_keys(name)).collect()
    };
    record
        .credits
        .iter()
        .filter(|credit| credit.role == bookclerk_plugin_sdk::CreditRole::Author)
        .any(|credit| !author_keys(&credit.name).is_disjoint(&ours))
}

/// Words that follow a name without being its last name.
const NAME_SUFFIXES: [&str; 9] = ["jr", "sr", "ii", "iii", "iv", "phd", "md", "dds", "esq"];

/// The keys of the authors `authors` names: the first initial and the last
/// name of each, lower-cased and without accents, so `J.R.R. Tolkien`,
/// `John Ronald Reuel Tolkien` and `Tolkien, J.R.R.` share one.
///
/// A name of one word has no initial, so the `King` of `King, Stephen` is not
/// `Karen King`. A comma may separate two authors or a last name from a first
/// one: two names with a single word besides initials on either side are read
/// as one inverted name. In a longer list, and beside a name such as
/// `B. Other`, both readings give a key. Suffixes such as
/// `Jr.` are left out.
fn author_keys(authors: &str) -> HashSet<(Option<char>, String)> {
    let mut keys = HashSet::new();
    let mut add = |words: &[String]| {
        if let (Some(first), Some(last)) = (words.first(), words.last()) {
            let initial = (words.len() > 1).then(|| first.chars().next()).flatten();
            keys.insert((initial, last.clone()));
        }
    };
    let lower = authors.to_lowercase();
    for group in lower.split([';', '&']).flat_map(|part| part.split(" and ")) {
        let names: Vec<Vec<String>> = group
            .split(',')
            .map(|name| {
                normalized_title(&bookclerk_resolve::normalize::clean_author(name))
                    .split(' ')
                    .filter(|word| !word.is_empty() && !NAME_SUFFIXES.contains(word))
                    .map(str::to_string)
                    .collect()
            })
            .filter(|words: &Vec<String>| !words.is_empty())
            .collect();
        // Initials aside: `Le Guin, Ursula K.` is one person.
        let single = |name: &[String]| name.iter().filter(|w| w.chars().count() > 1).count() <= 1;
        let inverted = |pair: &&[Vec<String>]| single(&pair[0]) || single(&pair[1]);
        // `B. Other` is a whole name beside another author, unlike `J.R.R.`
        // or `Ursula K.`.
        let initial = |word: &String| word.chars().count() == 1;
        let whole = |name: &Vec<String>| {
            name.first().is_some_and(initial) && !name.last().is_some_and(initial)
        };
        let one_inverted = names.len() == 2
            && !names.iter().any(whole)
            && names.windows(2).any(|pair| inverted(&pair));
        for name in names.iter().filter(|name| name.len() == 1 || !one_inverted) {
            add(name);
        }
        for pair in names.windows(2).filter(inverted) {
            add(&[pair[1].as_slice(), pair[0].as_slice()].concat());
        }
    }
    keys
}

/// `title` lower-cased, with punctuation dropped and whitespace collapsed,
/// so `Dune: Messiah` and `dune  messiah` compare equal.
fn normalized_title(title: &str) -> String {
    title
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// What came of a matched record ([`apply_record`]).
enum Applied {
    /// It filled these gaps.
    Filled(Gaps),
    /// It fills no gap the edition has.
    Nothing,
    /// The library came to vouch for the work after outside word led the
    /// search, so the edition stays unmarked.
    Superseded,
}

/// Writes the fields `matched` fills onto the edition, its work and its
/// expression, then marks the edition.
///
/// What outside word led to writes nothing once the library vouches for the
/// work.
///
/// # Returns
///
/// What came of the record.
async fn apply_record(
    library: &LibraryStore,
    book: &EnrichCandidate,
    gaps: Gaps,
    matched: &ProvidedRecord,
) -> Result<Applied> {
    let record = &matched.record;
    let fill = |gap: bool, value: Option<&String>| -> Option<String> {
        value
            .filter(|_| gap)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let subjects = fill(gaps.subjects, genre_labels_text(&record.genres).as_ref());
    let description = fill(gaps.description, record.description.as_ref());
    let cover_url = fill(gaps.cover, record.cover_url.as_ref());
    let language = fill(gaps.language, record.language.as_ref());
    let filled = Gaps {
        subjects: subjects.is_some(),
        description: description.is_some(),
        cover: cover_url.is_some(),
        language: language.is_some(),
    };
    if !filled.any() {
        return Ok(Applied::Nothing);
    }

    // The work's ids and its authors' first: the edition is marked last, so a
    // failed write leaves it unmarked and the next run asks again (#640).
    //
    // The catalog's own ids for the work's authors, so the person's works
    // join across stores by the catalog id as they do by a store's. They come
    // before the work's ids: two works join only when they share an author,
    // whose name a translation may spell another way.
    if let Some(work_id) = &book.work_id {
        let people: Vec<(String, String)> = record
            .credits
            .iter()
            // Only authors: an author's id must never reach a narrator or
            // translator of the same name.
            .filter(|c| c.role == bookclerk_plugin_sdk::CreditRole::Author)
            .filter_map(|c| {
                let id = c.store_contributor_id.as_deref()?;
                Some((c.name.clone(), id.to_string()))
            })
            .collect();
        if !people.is_empty() {
            library
                .attach_catalog_contributor_ids(work_id, &matched.provider, &people, book.led_by())
                .await?;
        }
    }
    // The work's Open Library, catalog and source ids. A record may carry
    // several of one scheme: a translation names its own work and the
    // original's, and several sources may each name the work.
    if let Some(work_id) = &book.work_id {
        let mut work_id = work_id.clone();
        for id in &record.identifiers {
            let scheme = match id.scheme {
                IdentifierScheme::OpenLibraryWork => {
                    bookclerk_resolve::IdentifierScheme::OpenLibraryWork
                }
                IdentifierScheme::CatalogWork => bookclerk_resolve::IdentifierScheme::CatalogWork,
                IdentifierScheme::SourceWork => bookclerk_resolve::IdentifierScheme::SourceWork,
                IdentifierScheme::Isbn
                | IdentifierScheme::Asin
                | IdentifierScheme::OpenLibraryEdition
                | IdentifierScheme::HardcoverBook
                | IdentifierScheme::HardcoverEdition
                | IdentifierScheme::CatalogEdition
                | IdentifierScheme::SourceEdition => continue,
            };
            work_id = library
                .add_work_identifier_led_by(&work_id, scheme, &id.value, book.led_by())
                .await?;
        }
    }
    let marked = library
        .enrich_edition(
            &book.edition_id,
            &EditionEnrichment {
                description,
                subjects,
                cover_url,
                language,
                source: format!("{METADATA_ENRICH_SOURCE_PREFIX}{}", matched.provider),
                confidence: PROVIDER_CONFIDENCE,
                work_vouched: Some(book.work_vouched),
                ..EditionEnrichment::default()
            },
        )
        .await?;
    Ok(if marked {
        Applied::Filled(filled)
    } else {
        Applied::Superseded
    })
}

/// First non-empty author token from a comma/semicolon/ampersand-separated list.
fn primary_author(authors: &str) -> Option<&str> {
    authors
        .split([',', ';', '&'])
        .map(str::trim)
        .find(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use bookclerk_enrich::{ChaptersAnswer, ProviderFailure};
    use bookclerk_library::{NewBook, WorkEnrichment};
    use bookclerk_plugin_sdk::{GenreLabel, Identifier, MetadataChaptersParams};

    use super::*;

    /// Answers ISBN lookups and title searches from fixed records, and
    /// counts the asks.
    #[derive(Default)]
    struct Fixed {
        by_isbn: Vec<(String, MetadataRecord)>,
        search: Vec<MetadataRecord>,
        fail: bool,
        asks: Mutex<Vec<String>>,
    }

    impl Fixed {
        fn answer(&self, records: Vec<MetadataRecord>) -> MetadataAnswer {
            MetadataAnswer {
                records: records
                    .into_iter()
                    .map(|record| ProvidedRecord {
                        provider: "openlibrary".into(),
                        record,
                    })
                    .collect(),
                failures: if self.fail {
                    vec![ProviderFailure {
                        provider: "broken".into(),
                        message: "down".into(),
                        retry_after: None,
                    }]
                } else {
                    Vec::new()
                },
            }
        }
    }

    #[async_trait]
    impl MetadataProviders for Fixed {
        fn provider_keys(&self) -> Vec<String> {
            vec![String::from("test-provider")]
        }

        async fn lookup(&self, params: &MetadataLookupParams) -> MetadataAnswer {
            let isbn = params.identifiers[0].value.clone();
            self.asks.lock().unwrap().push(format!("isbn:{isbn}"));
            self.answer(
                self.by_isbn
                    .iter()
                    .filter(|(i, _)| *i == isbn)
                    .map(|(_, r)| r.clone())
                    .collect(),
            )
        }

        async fn search(&self, params: &MetadataSearchParams) -> MetadataAnswer {
            self.asks.lock().unwrap().push(format!(
                "search:{}:{}",
                params.title,
                params.author.as_deref().unwrap_or("")
            ));
            self.answer(self.search.clone())
        }

        async fn chapters(&self, _params: &MetadataChaptersParams) -> ChaptersAnswer {
            ChaptersAnswer::default()
        }
    }

    fn opts(max_requests: usize) -> MetadataEnrichOptions {
        MetadataEnrichOptions {
            min_interval: Duration::ZERO,
            max_requests,
            retry_after: DEFAULT_RETRY_AFTER,
        }
    }

    fn author(name: &str) -> bookclerk_plugin_sdk::Credit {
        bookclerk_plugin_sdk::Credit {
            name: name.into(),
            role: bookclerk_plugin_sdk::CreditRole::Author,
            ..Default::default()
        }
    }

    fn ol_record(title: &str) -> MetadataRecord {
        MetadataRecord {
            title: title.into(),
            description: Some("A blurb".into()),
            genres: vec![GenreLabel::flat("Fiction"), GenreLabel::flat("Space")],
            cover_url: Some("https://covers.openlibrary.org/b/id/1-L.jpg".into()),
            language: Some("eng".into()),
            identifiers: vec![Identifier {
                scheme: IdentifierScheme::OpenLibraryWork,
                value: "OL45883W".into(),
                marketplace: None,
            }],
            ..MetadataRecord::default()
        }
    }

    async fn store_with(books: &[(&str, &str, Option<&str>)]) -> (LibraryStore, Vec<String>) {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        store
            .upsert_account("libro", "user@example.com", "us", None, true, "libro")
            .await
            .unwrap();
        let mut uuids = Vec::new();
        for (product_id, title, isbn) in books {
            let mut seed = NewBook::minimal(*product_id, "user@example.com", "us", *title);
            seed.source = "libro".into();
            seed.plugin_key = "libro".into();
            seed.asin = None;
            seed.isbn = isbn.map(str::to_string);
            seed.authors = Some("Ann Author, Bob Other".into());
            uuids.push(store.upsert_book(&seed).await.unwrap().holding_id);
        }
        (store, uuids)
    }

    /// The enricher's view of the edition `holding` holds, after a run.
    async fn filled(store: &LibraryStore, holding: &str) -> EnrichCandidate {
        let edition = store.edition_of_holding(holding).await.unwrap().unwrap();
        store
            .enrich_candidates_page(None, 200)
            .await
            .unwrap()
            .candidates
            .into_iter()
            .find(|candidate| candidate.edition_id == edition)
            .expect("a held edition is a candidate")
    }

    #[tokio::test]
    async fn a_records_author_ids_are_attached_to_the_works_people() {
        use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
        let (store, _) = store_with(&[("p1", "Dune", Some("978-0-441-17271-9"))]).await;
        let mut record = ol_record("Dune");
        record.identifiers.push(Identifier {
            scheme: IdentifierScheme::CatalogWork,
            value: "w06afkfdx4vvws5xj6gn2t8yhq3".into(),
            marketplace: None,
        });
        for value in ["goodreads:44767458", "shop: Dune"] {
            record.identifiers.push(Identifier {
                scheme: IdentifierScheme::SourceWork,
                value: value.into(),
                marketplace: None,
            });
        }
        record.credits = vec![
            bookclerk_plugin_sdk::Credit {
                name: "Ann Author".into(),
                role: bookclerk_plugin_sdk::CreditRole::Author,
                store_contributor_id: Some("OL7A".into()),
                ..bookclerk_plugin_sdk::Credit::default()
            },
            bookclerk_plugin_sdk::Credit {
                name: "Bob Other".into(),
                role: bookclerk_plugin_sdk::CreditRole::Author,
                ..bookclerk_plugin_sdk::Credit::default()
            },
        ];
        let providers = Fixed {
            by_isbn: vec![("9780441172719".into(), record)],
            ..Fixed::default()
        };
        let n = enrich_books_from_metadata(&store, &providers, &opts(5))
            .await
            .unwrap();
        assert_eq!(n, 1);
        use bookclerk_library::entities::{contributor_identifiers, contributors};
        let ids = contributor_identifiers::Entity::find()
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(ids.len(), 1);
        assert_eq!(
            (
                ids[0].scheme.as_str(),
                ids[0].marketplace.as_str(),
                ids[0].value.as_str()
            ),
            ("openlibrary", "", "OL7A")
        );
        let ann = contributors::Entity::find()
            .filter(contributors::Column::Name.eq("Ann Author"))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ids[0].contributor_id, ann.id);
        // The work keeps every id the record names it by.
        let mut works: Vec<(String, String)> =
            bookclerk_library::entities::work_identifiers::Entity::find()
                .all(store.db())
                .await
                .unwrap()
                .into_iter()
                .map(|row| (row.scheme, row.value))
                .collect();
        works.sort();
        assert_eq!(
            works,
            [
                ("catalog_work", "W06AFKFDX4VVWS5XJ6GN2T8YHQ3"),
                ("openlibrary_work", "OL45883W"),
                ("source_work", "goodreads:44767458"),
                ("source_work", "shop:Dune"),
            ]
            .map(|(scheme, value)| (scheme.to_string(), value.to_string()))
        );
    }

    /// A translation's record names its own work and the original's: the
    /// two titles become one work with both recordings, and the run goes on
    /// filling the edition it started with.
    #[tokio::test]
    async fn a_translations_record_joins_the_original() {
        let (store, uuids) = store_with(&[
            ("p1", "Dune", Some("978-0-441-17271-9")),
            ("p2", "Der Wüstenplanet", Some("978-3-453-31717-8")),
        ])
        .await;
        let named = |title: &str, ids: &[&str]| MetadataRecord {
            identifiers: ids
                .iter()
                .map(|value| Identifier {
                    scheme: IdentifierScheme::CatalogWork,
                    value: (*value).into(),
                    marketplace: None,
                })
                .collect(),
            ..ol_record(title)
        };
        let (original, translation) =
            ("W06AFKFDX4VVWS5XJ6GN2T8YHQ3", "W06AFKFDX4VVWS5XJ6GN2T8YHQ4");
        let providers = Fixed {
            by_isbn: vec![
                ("9780441172719".into(), named("Dune", &[original])),
                (
                    "9783453317178".into(),
                    named("Der Wüstenplanet", &[translation, original]),
                ),
            ],
            ..Fixed::default()
        };
        let n = enrich_books_from_metadata(&store, &providers, &opts(5))
            .await
            .unwrap();
        assert_eq!(n, 2);
        let (first, second) = (
            filled(&store, &uuids[0]).await,
            filled(&store, &uuids[1]).await,
        );
        assert_eq!(first.work_id, second.work_id, "one work");
        assert_ne!(first.edition_id, second.edition_id, "two editions");
        for book in [first, second] {
            assert_eq!(book.enrich_source.as_deref(), Some("metadata:openlibrary"));
        }
    }

    /// The library confirms a title while the record outside word led to is
    /// being written: neither its ids nor its texts reach the work, and the
    /// edition is left for the next run.
    #[tokio::test]
    async fn a_record_that_followed_outside_word_fills_no_confirmed_work() {
        use bookclerk_library::entities::{contributor_identifiers, work_identifiers};
        use sea_orm::EntityTrait;
        let (store, uuids) = store_with(&[("p1", "Dune", Some("9780441172719"))]).await;
        let before = filled(&store, &uuids[0]).await;
        assert!(before.work_vouched);
        let stale = EnrichCandidate {
            work_vouched: false,
            ..before.clone()
        };
        let mut record = ol_record("Dune");
        record.credits = vec![bookclerk_plugin_sdk::Credit {
            name: "Ann Author".into(),
            role: bookclerk_plugin_sdk::CreditRole::Author,
            store_contributor_id: Some("OL7A".into()),
            ..bookclerk_plugin_sdk::Credit::default()
        }];
        let matched = ProvidedRecord {
            provider: "openlibrary".into(),
            record,
        };
        let applied = apply_record(&store, &stale, Gaps::of(&stale), &matched)
            .await
            .unwrap();
        assert!(matches!(applied, Applied::Superseded));
        assert_eq!(filled(&store, &uuids[0]).await, before);
        let people = contributor_identifiers::Entity::find().all(store.db());
        assert!(people.await.unwrap().is_empty());
        let works = work_identifiers::Entity::find().all(store.db());
        assert!(works.await.unwrap().is_empty());

        // The library's own search fills it.
        let applied = apply_record(&store, &before, Gaps::of(&before), &matched)
            .await
            .unwrap();
        assert!(matches!(applied, Applied::Filled(_)));
        let people = contributor_identifiers::Entity::find().all(store.db());
        assert_eq!(people.await.unwrap().len(), 1);
        let works = work_identifiers::Entity::find().all(store.db());
        assert_eq!(works.await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn isbn_titles_are_looked_up_and_marked() {
        let (store, uuids) = store_with(&[("p1", "Dune", Some("978-0-441-17271-9"))]).await;
        let providers = Fixed {
            by_isbn: vec![("9780441172719".into(), ol_record("Dune"))],
            ..Fixed::default()
        };
        let n = enrich_books_from_metadata(&store, &providers, &opts(5))
            .await
            .unwrap();
        assert_eq!(n, 1);
        let book = filled(&store, &uuids[0]).await;
        assert_eq!(book.description.as_deref(), Some("A blurb"));
        assert_eq!(book.subjects.as_deref(), Some("Fiction; Space"));
        assert_eq!(book.language.as_deref(), Some("eng"));
        assert_eq!(
            book.cover_url.as_deref(),
            Some("https://covers.openlibrary.org/b/id/1-L.jpg")
        );
        assert_eq!(book.enrich_source.as_deref(), Some("metadata:openlibrary"));

        // A second run skips the marked title without asking again.
        let again = enrich_books_from_metadata(&store, &providers, &opts(5))
            .await
            .unwrap();
        assert_eq!(again, 0);
        assert_eq!(providers.asks.lock().unwrap().len(), 1);
    }

    #[test]
    fn authors_match_however_their_names_are_written() {
        let same = |ours: &str, theirs: &str| !author_keys(ours).is_disjoint(&author_keys(theirs));
        for (ours, theirs) in [
            ("King, Stephen", "Stephen King"),
            ("Le Guin, Ursula K.", "Ursula K. Le Guin"),
            ("Tolkien, J.R.R.", "John Ronald Reuel Tolkien"),
            ("Ann Author, Bob Other", "Bob Other"),
            ("Ann Author, Bob Other, Voltaire", "Bob Other"),
            ("Ann Author, B. Other", "Ann Author"),
            ("Ann Author, B. Other", "Bob Other"),
            ("Plato, Homer", "Homer"),
            ("Vonnegut Jr., Kurt", "Kurt Vonnegut"),
        ] {
            assert!(same(ours, theirs), "{ours} is {theirs}");
        }
        for (ours, theirs) in [
            ("King, Stephen", "Karen King"),
            ("King, Stephen", "Sam Stephen"),
            ("Le Guin, Ursula K.", "Larry Guin"),
            ("Ann Author, Bob Other", "Bob Author"),
        ] {
            assert!(!same(ours, theirs), "{ours} is not {theirs}");
        }
    }

    #[test]
    fn credited_authors_are_compared_one_by_one() {
        let credited = |names: &[&str]| EnrichCandidate {
            authors: Some(names.join(", ")),
            credited_authors: names.iter().map(ToString::to_string).collect(),
            ..EnrichCandidate::default()
        };
        let by = |name: &str| MetadataRecord {
            credits: vec![author(name)],
            ..MetadataRecord::default()
        };
        for names in [["Prince", "Dan Piepenbring"], ["Dan Piepenbring", "Prince"]] {
            let book = credited(&names);
            assert!(shares_an_author(&book, &by("Dan Piepenbring")), "{names:?}");
            assert!(shares_an_author(&book, &by("Prince")), "{names:?}");
            assert!(!shares_an_author(&book, &by("Dan Prince")), "{names:?}");
        }
        assert!(!shares_an_author(
            &credited(&["Le Guin, Ursula K."]),
            &by("Larry Guin")
        ));
    }

    #[tokio::test]
    async fn titles_without_isbn_are_searched_and_must_match_exactly() {
        let (store, uuids) =
            store_with(&[("p1", "Foundation", None), ("p2", "Unrelated Book", None)]).await;
        let mut sequel = ol_record("Foundation and Empire");
        sequel.description = Some("The sequel's blurb".into());
        let mut namesake = ol_record("Foundation");
        namesake.description = Some("Another book's blurb".into());
        namesake.credits = vec![author("Bea Author"), author("A. Other")];
        let mut uncredited = ol_record("Foundation");
        uncredited.description = Some("Who knows whose blurb".into());
        let mut wanted = ol_record(" FOUNDATION. ");
        wanted.credits = vec![author("A. Author")];
        let providers = Fixed {
            search: vec![
                ol_record("Something Else"),
                sequel,
                namesake,
                uncredited,
                wanted,
            ],
            ..Fixed::default()
        };
        let n = enrich_books_from_metadata(&store, &providers, &opts(5))
            .await
            .unwrap();
        assert_eq!(n, 1, "only the exactly matching title is filled");
        let matched = filled(&store, &uuids[0]).await;
        assert_eq!(matched.description.as_deref(), Some("A blurb"));
        let skipped = filled(&store, &uuids[1]).await;
        assert_eq!(skipped.description, None);
        assert_eq!(
            skipped.enrich_source, None,
            "an unmatched title stays unmarked"
        );
        let asks = providers.asks.lock().unwrap().clone();
        assert!(
            asks.contains(&"search:Foundation:Ann Author".to_string()),
            "{asks:?}"
        );
    }

    #[tokio::test]
    async fn the_cap_stops_the_run() {
        let (store, _) = store_with(&[
            ("p1", "One", Some("9780441172719")),
            ("p2", "Two", Some("9780553293357")),
        ])
        .await;
        let providers = Fixed::default();
        enrich_books_from_metadata(&store, &providers, &opts(1))
            .await
            .unwrap();
        assert_eq!(providers.asks.lock().unwrap().len(), 1);
    }

    /// A library longer than one page is read to the end, each title once.
    #[tokio::test]
    async fn every_page_of_the_library_is_read() {
        let isbns = [
            "9780441172719",
            "9780553293357",
            "9780141439518",
            "9780141439600",
            "9780140449136",
        ];
        let books: Vec<(String, String)> = isbns
            .iter()
            .enumerate()
            .map(|(i, isbn)| (format!("p{i}"), (*isbn).to_string()))
            .collect();
        let seeds: Vec<(&str, &str, Option<&str>)> = books
            .iter()
            .map(|(p, isbn)| (p.as_str(), p.as_str(), Some(isbn.as_str())))
            .collect();
        let (store, _) = store_with(&seeds).await;
        let providers = Fixed {
            by_isbn: isbns
                .iter()
                .map(|isbn| ((*isbn).to_string(), ol_record("Any")))
                .collect(),
            ..Fixed::default()
        };
        let n = enrich_books_from_metadata(&store, &providers, &opts(50))
            .await
            .unwrap();
        assert_eq!(n, isbns.len(), "every title on every page was filled");
        assert_eq!(providers.asks.lock().unwrap().len(), isbns.len());
    }

    /// A run whose budget is spent reads no further page of the library.
    #[tokio::test]
    async fn a_spent_budget_reads_no_further_page() {
        let (store, _) = store_with(&[
            ("p1", "A", Some("9780441172719")),
            ("p2", "B", Some("9780553293357")),
            ("p3", "C", Some("9780141439518")),
        ])
        .await;
        let providers = Fixed::default();
        // Nothing is asked with no budget; with one request, only the first
        // page's first title is.
        enrich_books_from_metadata(&store, &providers, &opts(0))
            .await
            .unwrap();
        assert!(providers.asks.lock().unwrap().is_empty());
        enrich_books_from_metadata(&store, &providers, &opts(1))
            .await
            .unwrap();
        assert_eq!(providers.asks.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn the_work_gets_the_fill_even_when_another_provider_failed() {
        let (store, uuids) = store_with(&[("p1", "Dune", Some("9780441172719"))]).await;
        let work_id = store
            .work_of_holding(&uuids[0])
            .await
            .unwrap()
            .expect("upsert resolves a work");
        let providers = Fixed {
            by_isbn: vec![("9780441172719".into(), ol_record("Dune"))],
            fail: true,
            ..Fixed::default()
        };
        assert_eq!(
            enrich_books_from_metadata(&store, &providers, &opts(5))
                .await
                .unwrap(),
            1
        );
        let work = store.get_work(&work_id).await.unwrap().expect("work");
        assert_eq!(work.description.as_deref(), Some("A blurb"));
        assert_eq!(work.subjects.as_deref(), Some("Fiction; Space"));
        assert_eq!(
            work.cover_url.as_deref(),
            Some("https://covers.openlibrary.org/b/id/1-L.jpg")
        );
    }

    /// A title with every field filled is never asked. A title marked by
    /// an earlier fill (here the legacy Open Library mark) that still has
    /// gaps is asked once more; with no match the ask is recorded, and the
    /// next run leaves it alone.
    #[tokio::test]
    async fn complete_rows_are_skipped_and_marked_rows_with_gaps_asked_again() {
        let (store, uuids) = store_with(&[
            ("p1", "Full", Some("9780441172719")),
            ("p2", "Legacy", Some("9780553293357")),
        ])
        .await;
        let full = store.edition_of_holding(&uuids[0]).await.unwrap().unwrap();
        store
            .enrich_edition(
                &full,
                &EditionEnrichment {
                    description: Some("d".into()),
                    language: Some("en".into()),
                    cover_url: Some("https://x/c.jpg".into()),
                    subjects: Some("s".into()),
                    source: "audible".into(),
                    confidence: 0.9,
                    ..EditionEnrichment::default()
                },
            )
            .await
            .unwrap();
        let legacy = store.edition_of_holding(&uuids[1]).await.unwrap().unwrap();
        store
            .enrich_edition(
                &legacy,
                &EditionEnrichment {
                    source: "openlibrary".into(),
                    ..EditionEnrichment::default()
                },
            )
            .await
            .unwrap();
        let providers = Fixed::default();
        for _ in 0..2 {
            assert_eq!(
                enrich_books_from_metadata(&store, &providers, &opts(5))
                    .await
                    .unwrap(),
                0
            );
        }
        assert_eq!(
            providers.asks.lock().unwrap().clone(),
            ["isbn:9780553293357"],
            "only the title with gaps, and only once"
        );
        let tried = gap_attempts(&providers, DEFAULT_RETRY_AFTER)
            .waiting(&store, &[full, legacy.clone()])
            .await
            .unwrap();
        assert_eq!(tried, std::collections::HashSet::from([legacy]));
    }

    /// Titles that never match spend the budget once, then wait, so the
    /// next run's requests go to titles that were not asked yet.
    #[tokio::test]
    async fn unmatched_titles_give_the_budget_to_the_rest() {
        let (store, uuids) = store_with(&[
            ("p1", "A", Some("9780441172719")),
            ("p2", "B", Some("9780553293357")),
            ("p3", "C", Some("9780141439518")),
        ])
        .await;
        let providers = Fixed {
            by_isbn: vec![("9780141439518".into(), ol_record("C"))],
            ..Fixed::default()
        };
        let mut filled_titles = 0;
        for _ in 0..3 {
            filled_titles += enrich_books_from_metadata(&store, &providers, &opts(1))
                .await
                .unwrap();
        }
        assert_eq!(filled_titles, 1, "the third run reaches the third title");
        assert_eq!(providers.asks.lock().unwrap().len(), 3, "each asked once");
        assert_eq!(
            filled(&store, &uuids[2]).await.description.as_deref(),
            Some("A blurb")
        );
        // Once the wait is over they are asked again.
        let retry = MetadataEnrichOptions {
            retry_after: Duration::ZERO,
            ..opts(5)
        };
        enrich_books_from_metadata(&store, &providers, &retry)
            .await
            .unwrap();
        assert_eq!(providers.asks.lock().unwrap().len(), 5);
    }

    /// An ask a provider failed is not recorded: the next run asks again.
    #[tokio::test]
    async fn a_failed_ask_is_asked_again_next_run() {
        let (store, _) = store_with(&[("p1", "A", Some("9780441172719"))]).await;
        let providers = Fixed {
            fail: true,
            ..Fixed::default()
        };
        for _ in 0..2 {
            enrich_books_from_metadata(&store, &providers, &opts(5))
                .await
                .unwrap();
        }
        assert_eq!(providers.asks.lock().unwrap().len(), 2);
    }

    /// With no provider deployed, nothing is read or asked.
    #[tokio::test]
    async fn no_provider_asks_nothing() {
        let (store, _) = store_with(&[("p1", "A", Some("9780441172719"))]).await;
        let n =
            enrich_books_from_metadata(&store, &bookclerk_enrich::NoMetadataProviders, &opts(5))
                .await
                .unwrap();
        assert_eq!(n, 0);
    }

    #[tokio::test]
    async fn a_record_that_fills_nothing_leaves_the_title_unmarked() {
        let (store, uuids) = store_with(&[("p1", "Dune", Some("9780441172719"))]).await;
        let providers = Fixed {
            by_isbn: vec![(
                "9780441172719".into(),
                MetadataRecord {
                    title: "Dune".into(),
                    description: Some("   ".into()),
                    ..MetadataRecord::default()
                },
            )],
            ..Fixed::default()
        };
        assert_eq!(
            enrich_books_from_metadata(&store, &providers, &opts(5))
                .await
                .unwrap(),
            0
        );
        let book = filled(&store, &uuids[0]).await;
        assert_eq!(book.enrich_source, None);
    }

    #[test]
    fn helpers() {
        assert_eq!(primary_author(" & Ann; Bob"), Some("Ann"));
        assert_eq!(primary_author(" , "), None);
        for (ours, theirs, same) in [
            ("J.R.R. Tolkien", "John Ronald Reuel Tolkien", true),
            ("Tolkien, J.R.R.", "J. R. R. Tolkien", true),
            ("Martin Luther King, Jr.", "Martin Luther King, Jr.", true),
            ("Martin Luther King", "Martin Luther King Jr.", true),
            ("Neil Gaiman and Terry Pratchett", "Terry Pratchett", true),
            ("Ann Author, Ned Second", "Ned Second", true),
            ("Gabriel García Márquez", "Gabriel Garcia Marquez", true),
            ("Плато́н", "ПЛАТОН", true),
            ("Le Guin, Ursula K.", "Ursula K. Le Guin", true),
            ("Ann Author", "Bea Author", false),
            ("Ann Author, Bob Other", "Bea Author", false),
            ("Ann Author", "Ann Other", false),
            ("Ann Author", "", false),
        ] {
            let shared = !author_keys(ours).is_disjoint(&author_keys(theirs));
            assert_eq!(shared, same, "{ours} / {theirs}");
        }
        let answer = MetadataAnswer {
            records: vec![ProvidedRecord {
                provider: "p".into(),
                record: MetadataRecord::default(),
            }],
            failures: Vec::new(),
        };
        let all = Gaps {
            subjects: true,
            description: true,
            cover: true,
            language: true,
        };
        let titled = |title: &str| EnrichCandidate {
            title: title.into(),
            authors: Some("Ann Author".into()),
            ..EnrichCandidate::default()
        };
        assert!(
            first_title_match(&answer, &titled("Dune"), all).is_none(),
            "blank hit titles never match"
        );
        assert!(first_title_match(&answer, &titled("  "), all).is_none());
        assert_eq!(normalized_title("  Dune:  Messiah! "), "dune messiah");
    }

    #[test]
    fn gaps_report_each_field_on_its_own() {
        let none = Gaps {
            subjects: false,
            description: false,
            cover: false,
            language: false,
        };
        assert!(!none.any());
        let one = |field: usize| Gaps {
            subjects: field == 0,
            description: field == 1,
            cover: field == 2,
            language: field == 3,
        };
        let filled = |field: usize, value: &str| {
            let value = Some(value.to_string());
            match field {
                0 => MetadataRecord {
                    genres: value.map(GenreLabel::flat).into_iter().collect(),
                    ..MetadataRecord::default()
                },
                1 => MetadataRecord {
                    description: value,
                    ..MetadataRecord::default()
                },
                2 => MetadataRecord {
                    cover_url: value,
                    ..MetadataRecord::default()
                },
                _ => MetadataRecord {
                    language: value,
                    ..MetadataRecord::default()
                },
            }
        };
        for field in 0..4 {
            assert!(one(field).any(), "gap {field} alone counts");
            assert!(
                one(field).filled_by(&filled(field, "x")),
                "gap {field} filled"
            );
            assert!(
                !one(field).filled_by(&filled(field, "  ")),
                "gap {field} blank"
            );
            assert!(
                !one(field).filled_by(&filled((field + 1) % 4, "x")),
                "gap {field} is not filled by another field"
            );
        }
    }

    #[tokio::test]
    async fn a_record_that_fills_one_gap_marks_the_title() {
        let (store, uuids) = store_with(&[("p1", "Dune", Some("9780441172719"))]).await;
        let providers = Fixed {
            by_isbn: vec![(
                "9780441172719".into(),
                MetadataRecord {
                    title: "Dune".into(),
                    language: Some("en".into()),
                    ..MetadataRecord::default()
                },
            )],
            ..Fixed::default()
        };
        assert_eq!(
            enrich_books_from_metadata(&store, &providers, &opts(5))
                .await
                .unwrap(),
            1
        );
        let book = filled(&store, &uuids[0]).await;
        assert_eq!(book.language.as_deref(), Some("en"));
        assert_eq!(book.description, None);
        assert!(book.enrich_source.is_some(), "the title is marked");

        // The partial fill waits, then is asked again for the rest.
        enrich_books_from_metadata(&store, &providers, &opts(5))
            .await
            .unwrap();
        assert_eq!(providers.asks.lock().unwrap().len(), 1, "still waiting");
        let providers = Fixed {
            by_isbn: vec![("9780441172719".into(), ol_record("Dune"))],
            ..Fixed::default()
        };
        let retry = MetadataEnrichOptions {
            retry_after: Duration::ZERO,
            ..opts(5)
        };
        assert_eq!(
            enrich_books_from_metadata(&store, &providers, &retry)
                .await
                .unwrap(),
            1
        );
        let book = filled(&store, &uuids[0]).await;
        assert_eq!(book.language.as_deref(), Some("en"), "kept");
        assert_eq!(book.description.as_deref(), Some("A blurb"), "the rest");
    }

    #[tokio::test]
    async fn the_first_record_that_fills_a_gap_is_used() {
        let (store, uuids) = store_with(&[("p1", "Dune", Some("9780441172719"))]).await;
        let providers = Fixed {
            by_isbn: vec![
                (
                    "9780441172719".into(),
                    MetadataRecord {
                        title: "Dune".into(),
                        ..MetadataRecord::default()
                    },
                ),
                ("9780441172719".into(), ol_record("Dune")),
            ],
            ..Fixed::default()
        };
        assert_eq!(
            enrich_books_from_metadata(&store, &providers, &opts(5))
                .await
                .unwrap(),
            1
        );
        let book = filled(&store, &uuids[0]).await;
        assert_eq!(book.description.as_deref(), Some("A blurb"));
    }

    #[tokio::test]
    async fn a_described_work_keeps_its_own_values() {
        let (store, uuids) = store_with(&[("p1", "Dune", Some("9780441172719"))]).await;
        let work_id = store
            .work_of_holding(&uuids[0])
            .await
            .unwrap()
            .expect("upsert resolves a work");
        store
            .set_work_enrichment(
                &work_id,
                &WorkEnrichment {
                    description: Some("Another edition's blurb".into()),
                    ..WorkEnrichment::default()
                },
            )
            .await
            .unwrap();
        let providers = Fixed {
            by_isbn: vec![("9780441172719".into(), ol_record("Dune"))],
            ..Fixed::default()
        };
        assert_eq!(
            enrich_books_from_metadata(&store, &providers, &opts(5))
                .await
                .unwrap(),
            1
        );
        let work = store.get_work(&work_id).await.unwrap().expect("work");
        assert_eq!(work.description.as_deref(), Some("Another edition's blurb"));
        assert_eq!(
            work.cover_url.as_deref(),
            Some("https://covers.openlibrary.org/b/id/1-L.jpg"),
            "the work still takes what it lacked"
        );
        let book = filled(&store, &uuids[0]).await;
        assert_eq!(
            book.cover_url.as_deref(),
            Some("https://covers.openlibrary.org/b/id/1-L.jpg")
        );
    }
}
