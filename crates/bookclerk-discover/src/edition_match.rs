//! Matches held editions through the installed plugins, a turn at a time:
//! finds the ASIN of the ones without one, at the storefronts and metadata
//! providers that know ASINs, then fills the details they lack from the
//! providers. A store scan and the `edition_match` job run it (see
//! `docs/internals/jobs.md`).
//!
//! No store account is involved. An uploaded book is matched like one a
//! store sold, and the plugins are asked whether or not the library has an
//! account.
//!
//! A turn asks about a limited number of editions and says where the next
//! one goes on, so a large library is matched politely and never holds a
//! job worker for long. An edition whose ask left it unmatched is left
//! alone until its retry is due.

use std::sync::Arc;
use std::time::Duration;

use bookclerk_enrich::{match_edition, wants_edition_match, EditionMatch, MetadataProviders};
use bookclerk_library::{EnrichAttemptOutcome, EnrichCandidate, LibraryStore};
use bookclerk_source::ContentSource;
use tokio::time::sleep;

use crate::enrich_attempts::EnrichAttempts;
use crate::error::{DiscoverError, Result};
use crate::metadata_enrich::{
    fill_edition, gap_attempts, wants_fill, GapFill, DEFAULT_MIN_INTERVAL, DEFAULT_RETRY_AFTER,
};

/// How long an edition nobody knew an ASIN for waits before it is asked
/// about again (7 days), since a store may list it later.
pub const MATCH_RETRY_AFTER: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How long it waits when some plugin failed, which might have known the
/// book (1 day).
const UNSETTLED_RETRY_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// Editions in a row a step may go unanswered for before the turn gives the
/// step up: whoever it asks is down, and each further ask could wait out a
/// timeout.
const MAX_SILENCE: usize = 3;

/// Editions read per page.
#[cfg(not(test))]
const MATCH_PAGE: u64 = 100;

/// Editions read per page in tests, small so the tests' few editions span
/// several pages.
#[cfg(test)]
const MATCH_PAGE: u64 = 2;

/// What one turn does and how fast.
#[derive(Debug, Clone)]
pub struct EditionMatchOptions {
    /// Lowest confidence, 0–100, a match by ASIN is accepted at; `None`
    /// looks for no ASINs.
    pub match_min_confidence: Option<u8>,
    /// Whether missing details are filled from the providers.
    pub fill_gaps: bool,
    /// Most editions asked about in the turn; `None` for no limit.
    pub max_editions: Option<usize>,
    /// Pause before each edition asked about.
    pub min_interval: Duration,
}

impl EditionMatchOptions {
    /// Both steps, at the plugins' usual pace, for `max_editions`
    /// editions.
    #[must_use]
    pub fn paced(match_min_confidence: Option<u8>, max_editions: usize) -> Self {
        Self {
            match_min_confidence,
            fill_gaps: true,
            max_editions: Some(max_editions),
            min_interval: DEFAULT_MIN_INTERVAL,
        }
    }
}

/// The editions a match covers.
#[derive(Debug, Clone, Copy)]
pub enum EditionMatchScope<'a> {
    /// Every held edition of the library.
    Library,
    /// The held ones among these (`editions.id`), in id order.
    Editions(&'a [String]),
}

/// An edition a turn found an ASIN for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedEdition {
    /// The edition (`editions.id`).
    pub edition_id: String,
    /// Whether an upload or a drop folder brought it in.
    pub imported: bool,
}

/// What one turn did.
#[must_use]
#[derive(Debug, Default)]
pub struct EditionMatchTurn {
    /// Editions the plugins were asked about.
    pub asked: usize,
    /// Asked editions no plugin answered about.
    pub unanswered: usize,
    /// Editions that got their ASIN.
    pub matched: Vec<MatchedEdition>,
    /// Editions that got a detail they lacked.
    pub filled: usize,
    /// The last edition dealt with, when more are left: the next turn's
    /// `after`. `None` once the scope is done.
    pub next: Option<String>,
    /// Set when the turn ended because a plugin asked to be called less
    /// often: how long to wait before the next one, which goes on with the
    /// edition it was asked about.
    pub pause: Option<Duration>,
    /// Whether the turn ended because nobody it asks answers now.
    pub silent: bool,
    /// The library or client error that ended the turn. What the turn did
    /// before it stands, so [`Self::matched`] still counts.
    pub failure: Option<DiscoverError>,
}

/// Whether one step of a turn still gets answers.
#[derive(Debug, Default)]
struct StepSilence {
    /// Editions in a row it got no answer about.
    unanswered: usize,
}

impl StepSilence {
    /// Counts one ask.
    fn note(&mut self, answered: bool) {
        self.unanswered = if answered { 0 } else { self.unanswered + 1 };
    }

    /// Whether the step is given up for this turn.
    fn given_up(&self) -> bool {
        self.unanswered >= MAX_SILENCE
    }
}

/// Matches the editions of `scope` that come after `after`, until the scope
/// is done, the turn's limit is reached, a plugin asks to be left alone
/// for a while, nobody asked answers any more or `stop` says so.
///
/// With no plugin to ask nothing is read. A plugin's failure is counted; a
/// library failure ends the turn and is its
/// [`EditionMatchTurn::failure`].
///
/// # Arguments
///
/// * `library` - Library store read and written.
/// * `stores` - Storefronts that know ASINs
///   ([`bookclerk_enrich::asin_stores`]).
/// * `providers` - Deployed metadata providers.
/// * `opts` - What to do and how fast.
/// * `scope` - Which editions.
/// * `after` - The previous turn's [`EditionMatchTurn::next`]; `None` to
///   start.
/// * `stop` - Asked before each edition; true ends the turn there.
pub async fn match_editions(
    library: &LibraryStore,
    stores: &[Arc<dyn ContentSource>],
    providers: &dyn MetadataProviders,
    opts: &EditionMatchOptions,
    scope: EditionMatchScope<'_>,
    after: Option<&str>,
    stop: &(dyn Fn() -> bool + Sync),
) -> EditionMatchTurn {
    let mut turn = EditionMatchTurn::default();
    let provided = !providers.provider_keys().is_empty();
    let opts = EditionMatchOptions {
        // Stores name ASINs but fill no gaps.
        fill_gaps: opts.fill_gaps && provided,
        match_min_confidence: opts
            .match_min_confidence
            .filter(|_| provided || !stores.is_empty()),
        ..opts.clone()
    };
    if !opts.fill_gaps && opts.match_min_confidence.is_none() {
        return turn;
    }
    let asker = Asker::new(library, stores, providers, &opts);
    let result = run_turn(&asker, &opts, scope, after, stop, &mut turn).await;
    turn.failure = result.err();
    turn
}

/// [`match_editions`], noting what it does in `turn`.
///
/// # Errors
///
/// Returns an error when a library read or write fails.
async fn run_turn(
    asker: &Asker<'_>,
    opts: &EditionMatchOptions,
    scope: EditionMatchScope<'_>,
    after: Option<&str>,
    stop: &(dyn Fn() -> bool + Sync),
    turn: &mut EditionMatchTurn,
) -> Result<()> {
    let library = asker.library;
    let mut matching = StepSilence::default();
    let mut metadata = StepSilence::default();
    let mut after = after.map(str::to_owned);
    loop {
        let (page, next) = read_page(library, scope, after.as_deref()).await?;
        let ids: Vec<String> = page.iter().map(|book| book.edition_id.clone()).collect();
        let unmatched = asker.matching.waiting(library, &ids).await?;
        let unfilled = asker.metadata.waiting(library, &ids).await?;
        for book in page {
            let id = book.edition_id.clone();
            let min_confidence = opts
                .match_min_confidence
                .filter(|_| wants_edition_match(&book) && !unmatched.contains(&id));
            let fill = opts.fill_gaps && !unfilled.contains(&id);
            if min_confidence.is_none() && !(fill && wants_fill(&book)) {
                after = Some(id);
                continue;
            }
            // An empty cursor sorts before every edition: a turn that ends
            // at once is still not the end of the scope.
            let here = Some(after.clone().unwrap_or_default());
            let match_off = opts.match_min_confidence.is_none() || matching.given_up();
            if match_off && (!opts.fill_gaps || metadata.given_up()) {
                turn.next = here;
                turn.silent = true;
                return Ok(());
            }
            let min_confidence = min_confidence.filter(|_| !matching.given_up());
            let fill = fill && !metadata.given_up();
            if min_confidence.is_none() && !(fill && wants_fill(&book)) {
                // Its step is given up: a later match asks again.
                after = Some(id);
                continue;
            }
            if stop() || opts.max_editions.is_some_and(|max| turn.asked >= max) {
                turn.next = here;
                return Ok(());
            }
            sleep(opts.min_interval).await;
            turn.asked += 1;
            let steps = Steps {
                min_confidence,
                fill,
            };
            let mut asked = Asked::default();
            if let Err(err) = asker.ask(book, steps, turn, &mut asked).await {
                // The book was removed meanwhile, or the library is broken.
                let held = library
                    .enrich_candidates_of(std::slice::from_ref(&id))
                    .await?;
                if !held.is_empty() {
                    return Err(err);
                }
                tracing::debug!(edition_id = %id, error = %err, "edition gone while matched");
            }
            if let Some(pause) = asked.pause {
                turn.asked -= 1;
                turn.next = here;
                turn.pause = Some(pause);
                return Ok(());
            }
            if let Some(answered) = asked.matching {
                matching.note(answered);
            }
            if let Some(answered) = asked.metadata {
                metadata.note(answered);
            }
            if asked.matching != Some(true) && asked.metadata != Some(true) {
                turn.unanswered += 1;
            }
            after = Some(id);
        }
        match next {
            Some(next) => after = Some(next),
            None => return Ok(()),
        }
    }
}

/// Which steps one edition gets.
struct Steps {
    /// Lowest confidence of a match by ASIN; `None` leaves the match out.
    min_confidence: Option<u8>,
    /// Whether missing details are filled.
    fill: bool,
}

/// The steps that were asked about one edition, and whether each got an
/// answer.
#[derive(Default)]
struct Asked {
    /// The match by ASIN.
    matching: Option<bool>,
    /// The missing details.
    metadata: Option<bool>,
    /// How long a plugin asked to be left alone, which ended the ask.
    pause: Option<Duration>,
}

/// Whom a turn asks, and where it records the asks.
struct Asker<'a> {
    /// Library store read and written.
    library: &'a LibraryStore,
    /// Deployed metadata providers.
    providers: &'a dyn MetadataProviders,
    /// Storefronts that know ASINs.
    stores: &'a [Arc<dyn ContentSource>],
    /// Asks that found no ASIN.
    matching: EnrichAttempts,
    /// Asks that left details open.
    metadata: EnrichAttempts,
}

impl<'a> Asker<'a> {
    /// Asks `stores` and `providers` as `opts` says.
    fn new(
        library: &'a LibraryStore,
        stores: &'a [Arc<dyn ContentSource>],
        providers: &'a dyn MetadataProviders,
        opts: &EditionMatchOptions,
    ) -> Self {
        // A lower bar may take a candidate a higher one left, and another
        // store may know a book the others did not, so both are part of the
        // name.
        let mut keys: Vec<&str> = stores.iter().map(|s| s.plugin_key()).collect();
        keys.sort_unstable();
        let name = format!(
            "asin@{}[{}]",
            opts.match_min_confidence.unwrap_or(100),
            keys.join(",")
        );
        Self {
            library,
            stores,
            providers,
            matching: EnrichAttempts::new(
                &name,
                providers,
                MATCH_RETRY_AFTER,
                UNSETTLED_RETRY_AFTER,
            ),
            metadata: gap_attempts(providers, DEFAULT_RETRY_AFTER),
        }
    }

    /// Takes `book` through `steps`, noting the results in `turn` and who
    /// answered in `asked`.
    ///
    /// # Errors
    ///
    /// Returns an error when a library read or write fails.
    async fn ask(
        &self,
        mut book: EnrichCandidate,
        steps: Steps,
        turn: &mut EditionMatchTurn,
        asked: &mut Asked,
    ) -> Result<()> {
        let id = book.edition_id.clone();
        if let Some(min_confidence) = steps.min_confidence {
            let imported = book.imported;
            let matched = || MatchedEdition {
                edition_id: id.clone(),
                imported,
            };
            let found = match_edition(
                self.library,
                self.stores,
                self.providers,
                &book,
                min_confidence,
            )
            .await;
            let found = match found {
                Ok(found) => found,
                Err(err) => {
                    // The ASIN is written first: an edition that has it now
                    // is not matched again, so it counts here.
                    let ids = std::slice::from_ref(&id);
                    let now = self.library.enrich_candidates_of(ids).await?.pop();
                    if now.is_some_and(|now| now.asin.is_some()) {
                        turn.matched.push(matched());
                    }
                    return Err(err.into());
                }
            };
            if let EditionMatch::Paused(pause) = found {
                asked.pause = Some(pause);
                return Ok(());
            }
            asked.matching = Some(found != EditionMatch::Unanswered);
            // How the ask is recorded: whether everybody answered, and what
            // came of it.
            let record = match found {
                EditionMatch::Matched { pause } => {
                    turn.matched.push(matched());
                    asked.pause = pause;
                    // The match filled some of the gaps.
                    let ids = std::slice::from_ref(&id);
                    if let Some(now) = self.library.enrich_candidates_of(ids).await?.pop() {
                        book = now;
                    }
                    // The ASIN stayed with another edition: the same match
                    // would be found again on every run.
                    let taken = book.asin.is_none();
                    taken.then_some((true, EnrichAttemptOutcome::Partial))
                }
                EditionMatch::Unmatched => Some((true, EnrichAttemptOutcome::Unmatched)),
                EditionMatch::Unsettled => Some((false, EnrichAttemptOutcome::Unmatched)),
                EditionMatch::Superseded => {
                    // What the library says now leads the next step, and the
                    // next match.
                    let ids = std::slice::from_ref(&id);
                    let Some(now) = self.library.enrich_candidates_of(ids).await?.pop() else {
                        return Ok(());
                    };
                    book = now;
                    // The library confirmed the work after the ASIN was
                    // written.
                    if book.asin.is_some() {
                        turn.matched.push(matched());
                    }
                    None
                }
                EditionMatch::Unanswered | EditionMatch::Paused(_) => None,
            };
            if let Some((settled, outcome)) = record {
                self.matching
                    .record(self.library, &id, settled, outcome)
                    .await?;
            }
        }
        if asked.pause.is_none() && steps.fill && wants_fill(&book) {
            let found = fill_edition(self.library, self.providers, &book, &self.metadata).await?;
            match found {
                GapFill::Filled { pause } => {
                    turn.filled += 1;
                    asked.pause = pause;
                }
                GapFill::Paused(pause) => asked.pause = Some(pause),
                GapFill::Unfilled | GapFill::Unanswered | GapFill::Superseded => {}
            }
            asked.metadata = Some(found != GapFill::Unanswered);
        }
        Ok(())
    }
}

/// The held editions of the scope's next page after `after`, and where the
/// page after it starts.
///
/// # Errors
///
/// Returns an error when the library cannot be read.
async fn read_page(
    library: &LibraryStore,
    scope: EditionMatchScope<'_>,
    after: Option<&str>,
) -> Result<(Vec<EnrichCandidate>, Option<String>)> {
    match scope {
        EditionMatchScope::Library => {
            let page = library.enrich_candidates_page(after, MATCH_PAGE).await?;
            Ok((page.candidates, page.next))
        }
        EditionMatchScope::Editions(ids) => {
            let mut left: Vec<String> = ids
                .iter()
                .filter(|id| after.is_none_or(|after| id.as_str() > after))
                .cloned()
                .collect();
            left.sort();
            left.dedup();
            let page = usize::try_from(MATCH_PAGE).unwrap_or(usize::MAX);
            let more = left.len() > page;
            left.truncate(page);
            let next = left.last().filter(|_| more).cloned();
            Ok((library.enrich_candidates_of(&left).await?, next))
        }
    }
}

#[cfg(test)]
#[path = "edition_match_tests.rs"]
mod tests;
