//! The fill job: give each destination the stored books it lacks.
//!
//! A destination deployed after a book was delivered, or one whose filter
//! took the book later, has no copy of it. An ordinary acquire run writes
//! that copy too, but it also downloads whatever is pending. A fill
//! (`POST /api/library/fill`, `bookclerk library fill`) only copies: it
//! visits the acquired titles a destination lacks, the library's own and
//! the ones only a branch shares, and makes each copy from one another
//! destination holds, through the acquire's own `sync_missing` path. Every
//! store call is refused ([`NoStoreFetch`]).
//!
//! It is queued as an `acquire` job carrying
//! [`bookclerk_library::JobPayload::copies_only`]:
//!
//! - **Bounded.** The walk reads holdings in pages of [`FILL_PAGE`] and
//!   takes the node's work lock for one title at a time. After
//!   [`FILL_TURN_TITLES`] titles it checks the destinations again and gives
//!   its worker to whatever else is queued.
//! - **Resumable.** Its place is checkpointed after each visited title, so
//!   a restart goes on from there, and each title is visited once per job.
//!   Starting over is harmless too: a filled destination no longer lacks
//!   the title. A node with other destinations that takes the job for a
//!   turn keeps a place of its own in it.
//! - **Never a download.** A title stays acquired while it is filled and
//!   when it cannot be, and a copy that could not be made is recorded
//!   nowhere ([`bookclerk_acquire::Filling`]): a title that failed, and the
//!   background retry of a pending copy, are both an ordinary acquire's,
//!   which may ask the store. The job fails and names how many titles are
//!   left; another fill tries them again.
//!
//! A copy that failed for good is made again. One whose file went missing
//! is left as `output.missing_files` left it, unless its title is named.

use std::collections::BTreeSet;

use bookclerk_acquire::Filling;
use futures::future::BoxFuture;

use super::*;

/// Holdings read per page of the walk.
const FILL_PAGE: u64 = 64;

/// Titles visited before the job looks at the deployed destinations again
/// and lets waiting jobs have its worker.
const FILL_TURN_TITLES: u32 = 32;

/// How long a parked fill stays unclaimable, so the worker takes a waiting
/// job first; the fill is the older job and would be claimed at once
/// otherwise.
const FILL_TURN_PAUSE: chrono::Duration = chrono::Duration::seconds(2);

/// Places a walk keeps for destination sets other than the current one; the
/// oldest is dropped beyond that. Each node that shares the library brings
/// at most its own set.
const MAX_OTHER_PLACES: usize = 32;

/// Version of [`FillWalk`] as a job checkpoint.
const FILL_WALK_VERSION: u32 = 1;

/// Builds the destinations deployed here now. A fill asks before each turn,
/// so one deployed while it runs is filled too.
type Deployed<'a> = dyn Fn() -> BoxFuture<'a, anyhow::Result<bookclerk_acquire::AcquireDestinations>>
    + Send
    + Sync
    + 'a;

/// Whether a fill is for a title ([`FillScope::plugin_instance_id`]).
type InScope<'a> = dyn Fn(&AcquireTitle) -> bool + Sync + 'a;

/// The stored titles a fill is for.
#[derive(Debug, Clone, Copy, Default)]
pub struct FillScope<'a> {
    /// Only the titles this id names; every title when `None`.
    pub title: Option<&'a str>,
    /// Only the titles of the accounts this id or label names, which leaves
    /// out the ones only a branch shares.
    pub account: Option<&'a str>,
    /// Only the titles of this instance's plugin. The planner pins the job of
    /// a user limited to their own accounts when another person's account on
    /// another plugin has the same id.
    pub plugin_instance_id: Option<&'a str>,
}

impl FillScope<'_> {
    /// The plugin the scope is limited to; `None` for every plugin.
    ///
    /// # Errors
    ///
    /// Returns an error when the pinned instance does not exist or cannot be
    /// read.
    async fn plugin_key(
        &self,
        library: &bookclerk_library::LibraryStore,
    ) -> anyhow::Result<Option<String>> {
        let Some(raw) = self.plugin_instance_id else {
            return Ok(None);
        };
        let id = bookclerk_control_plane::PluginInstanceId::parse(raw)?;
        match bookclerk_control_plane::load_plugin_instance(library, &id).await? {
            Some(instance) => Ok(Some(instance.plugin_key)),
            None => Err(JobFailedForGood(format!("plugin instance {raw} is gone")).into()),
        }
    }
}

/// How far a fill of the whole library got: its checkpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct FillWalk {
    /// Titles that got a copy on a destination that lacked one.
    filled: u64,
    /// Where the walk stands for the destinations deployed here now.
    place: FillPlace,
    /// Where it stood for other destinations, oldest first: ones deployed
    /// here before, or on another node that shares the library and had the
    /// job for a turn. Going back to them goes on from there, so nodes that
    /// take turns each get through the library.
    others: Vec<FillPlace>,
}

/// How far a fill got for one set of destinations.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct FillPlace {
    /// The destinations filled. One deployed since lacks the titles already
    /// passed too, so the set with it starts from the first title.
    destinations: Vec<String>,
    /// Id of the last holding dealt with; `None` before the first.
    after: Option<String>,
    /// Titles one of the destinations still lacks.
    failed: u64,
    /// Destinations that did not answer in some turn, and so were not
    /// filled in it.
    unreachable: BTreeSet<String>,
}

/// What one visit to a title did. A title with several destinations to fill
/// can be both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct FillOutcome {
    /// A destination got its copy.
    filled: bool,
    /// A destination still lacks the title.
    failed: bool,
}

impl FillWalk {
    /// The walk `ctx` carries from an earlier claim, or one from the start.
    fn resume(ctx: Option<&JobExecCtx>) -> Self {
        ctx.and_then(|ctx| ctx.checkpoint.as_ref())
            .filter(|checkpoint| checkpoint.schema_version == FILL_WALK_VERSION)
            .and_then(|checkpoint| serde_json::from_str(&checkpoint.json).ok())
            .unwrap_or_default()
    }

    /// Goes on with the destinations `deployed` now: from where the walk
    /// stood for exactly those, else from the first title.
    fn go_on_with(&mut self, deployed: Vec<String>) {
        if self.place.destinations == deployed {
            return;
        }
        let known = self
            .others
            .iter()
            .position(|place| place.destinations == deployed);
        let next = match known {
            Some(at) => self.others.remove(at),
            None => FillPlace {
                destinations: deployed,
                ..FillPlace::default()
            },
        };
        let last = std::mem::replace(&mut self.place, next);
        if !last.destinations.is_empty() {
            self.others.push(last);
        }
        let excess = self.others.len().saturating_sub(MAX_OTHER_PLACES);
        self.others.drain(..excess);
    }

    /// Adds what happened to one title.
    fn add(&mut self, outcome: FillOutcome) {
        self.filled += u64::from(outcome.filled);
        self.place.failed += u64::from(outcome.failed);
    }

    /// Saves the walk under the job's fence. Without a job it does nothing.
    ///
    /// # Errors
    ///
    /// Returns a store or encoding error, or an error when the claim lost
    /// its fence.
    async fn save(
        &self,
        library: &bookclerk_library::LibraryStore,
        ctx: Option<&JobExecCtx>,
    ) -> anyhow::Result<()> {
        let Some(ctx) = ctx else { return Ok(()) };
        anyhow::ensure!(
            library
                .checkpoint_running_job(&ctx.fence, &self.checkpoint()?)
                .await?,
            "the fill lost its lease fence"
        );
        Ok(())
    }

    /// The walk as a job checkpoint.
    ///
    /// # Errors
    ///
    /// Returns the encoder's error.
    fn checkpoint(&self) -> serde_json::Result<bookclerk_plugin_abi::JobCheckpoint> {
        Ok(bookclerk_plugin_abi::JobCheckpoint {
            schema_version: FILL_WALK_VERSION,
            json: serde_json::to_string(self)?,
        })
    }

    /// The job's result.
    ///
    /// # Errors
    ///
    /// Returns [`JobFailedForGood`] when a destination still lacks a title,
    /// or was begun and is not deployed where the walk ended:
    /// running the same walk again at once would meet the same trouble.
    fn finish(self) -> anyhow::Result<String> {
        let FillPlace {
            destinations,
            failed,
            unreachable,
            ..
        } = self.place;
        // Ones another node was filling, or that were undeployed meanwhile.
        let unfinished: BTreeSet<String> = self
            .others
            .into_iter()
            .flat_map(|place| place.destinations)
            .filter(|id| !destinations.contains(id))
            .collect();
        let mut detail = format!("filled={} failed={failed}", self.filled);
        let complete = failed == 0 && unreachable.is_empty();
        if !unreachable.is_empty() {
            let ids: Vec<String> = unreachable.into_iter().collect();
            detail.push_str(&format!("; did not answer: {}", ids.join(", ")));
        }
        if !unfinished.is_empty() {
            let ids: Vec<String> = unfinished.into_iter().collect();
            detail.push_str(&format!("; not finished: {}", ids.join(", ")));
        } else if complete {
            return Ok(detail);
        }
        Err(JobFailedForGood(format!("{detail}; fill again to try what is left")).into())
    }
}

/// Gives each destination deployed here the acquired titles it lacks, from
/// a copy another destination holds (an administrator's fill, queued as an
/// acquire job carrying [`bookclerk_library::JobPayload::copies_only`]).
///
/// # Arguments
///
/// * `scope` - The titles it is for.
/// * `ctx` - The job it runs as.
///
/// # Errors
///
/// Returns an error when the scope's title names nothing stored or its
/// pinned instance is gone, no destination
/// answers, a read fails, the job is cancelled, or a destination still
/// lacks a title at the end.
pub async fn run_fill(
    state: &AppState,
    scope: &FillScope<'_>,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    state.config.read().await.paths().ensure_dirs()?;
    let deployed = || -> BoxFuture<'_, anyhow::Result<bookclerk_acquire::AcquireDestinations>> {
        Box::pin(async {
            let cfg = state.config.read().await.clone();
            Ok(bookclerk_plugin_host::build_acquire_destinations(
                &cfg,
                &*state.storage_registry().await,
                &std::collections::BTreeMap::new(),
            )?)
        })
    };
    fill_destinations(state, &deployed, scope, ctx).await
}

/// The ids of `destinations`, in their order.
fn ids_of(destinations: &bookclerk_acquire::AcquireDestinations) -> Vec<String> {
    destinations
        .items
        .iter()
        .map(|dest| dest.id.as_str().to_owned())
        .collect()
}

/// [`run_fill`] of the destinations `deployed` builds.
///
/// # Errors
///
/// As [`run_fill`].
async fn fill_destinations(
    state: &AppState,
    deployed: &Deployed<'_>,
    scope: &FillScope<'_>,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let library = state.library.read().await.clone();
    let plugin = scope.plugin_key(&library).await?;
    let in_scope = |title: &AcquireTitle| {
        plugin
            .as_deref()
            .is_none_or(|plugin| plugin == title.plugin_key)
    };
    let mut walk = FillWalk::resume(ctx);
    if let Some(title) = scope.title {
        let titles: Vec<AcquireTitle> = library
            .stored_titles_named(scope.account, title)
            .await?
            .into_iter()
            .filter(|t| t.status == AcquireStatus::Acquired && in_scope(t))
            .collect();
        if titles.is_empty() {
            return Err(JobFailedForGood(format!(
                "nothing to fill from: {title} names no stored book"
            ))
            .into());
        }
        loop {
            let now = deployed().await?;
            walk.go_on_with(ids_of(&now));
            let mut destinations = answering(&now, &mut walk).await?;
            for book in &titles {
                stop_when_cancelled(&library, ctx).await?;
                let outcome = fill_title(
                    state,
                    &mut destinations,
                    book,
                    Filling::FailedAndMissing,
                    ctx,
                    &walk,
                )
                .await?;
                walk.add(outcome);
            }
            // One deployed meanwhile gets the books too.
            if ids_of(&deployed().await?) == walk.place.destinations {
                return walk.finish();
            }
        }
    }
    loop {
        let now = deployed().await?;
        walk.go_on_with(ids_of(&now));
        let mut destinations = answering(&now, &mut walk).await?;
        let more = fill_turn(
            state,
            &library,
            &mut destinations,
            (scope.account, &in_scope),
            ctx,
            &mut walk,
        )
        .await?;
        if !more {
            // One deployed during the last turn starts the walk over.
            if ids_of(&deployed().await?) == walk.place.destinations {
                return walk.finish();
            }
            continue;
        }
        walk.save(&library, ctx).await?;
        if let Some(ctx) = ctx {
            if library.count_active_jobs().await? > 1 {
                let wake = Utc::now() + FILL_TURN_PAUSE;
                anyhow::ensure!(
                    library
                        .suspend_job(&ctx.fence, &walk.checkpoint()?, wake)
                        .await?,
                    "the fill lost its lease fence"
                );
                return Ok(format!(
                    "{JOB_SUSPENDED_DETAIL_PREFIX}{} (filled {} so far, other jobs take a turn)",
                    wake.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    walk.filled
                ));
            }
        }
    }
}

/// The destinations of `deployed` that answer now; the others are noted in
/// `walk` and left out of this turn.
///
/// # Errors
///
/// Returns an error when none answers.
async fn answering(
    deployed: &bookclerk_acquire::AcquireDestinations,
    walk: &mut FillWalk,
) -> anyhow::Result<bookclerk_acquire::AcquireDestinations> {
    let (destinations, unreachable) = deployed.reachable().await?;
    for (id, error) in unreachable {
        warn!(destination = %id, %error, "fill: destination unreachable, left out for now");
        walk.place.unreachable.insert(id.as_str().to_owned());
    }
    Ok(destinations)
}

/// Visits the next [`FILL_TURN_TITLES`] titles a destination lacks, from
/// where `walk` stands.
///
/// # Arguments
///
/// * `(account, in_scope)` - The account the titles are read for, and which
///   of them the fill is for.
///
/// # Returns
///
/// Whether more holdings may follow.
///
/// # Errors
///
/// Returns an error when a read or write fails or the job is cancelled.
async fn fill_turn(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    destinations: &mut bookclerk_acquire::AcquireDestinations,
    (account, in_scope): (Option<&str>, &InScope<'_>),
    ctx: Option<&JobExecCtx>,
    walk: &mut FillWalk,
) -> anyhow::Result<bool> {
    let mut visited = 0;
    loop {
        stop_when_cancelled(library, ctx).await?;
        let mut page = library
            .stored_titles_page(account, walk.place.after.as_deref(), FILL_PAGE)
            .await?;
        page.titles.retain(|title| in_scope(title));
        read_filters(library, destinations).await?;
        let lacking = lacking_copies(state, destinations, Filling::Failed).await;
        let titles = select_candidates(library, page.titles, &|_| false, Some(&lacking)).await?;
        for book in titles {
            stop_when_cancelled(library, ctx).await?;
            let outcome =
                fill_title(state, destinations, &book, Filling::Failed, ctx, walk).await?;
            walk.add(outcome);
            walk.place.after = Some(book.holding_id);
            walk.save(library, ctx).await?;
            visited += 1;
            if visited >= FILL_TURN_TITLES {
                return Ok(true);
            }
        }
        match page.next {
            Some(next) => walk.place.after = Some(next),
            None => return Ok(false),
        }
    }
}

/// What candidate selection looks for on `destinations` now.
async fn lacking_copies<'a>(
    state: &AppState,
    destinations: &'a bookclerk_acquire::AcquireDestinations,
    filling: Filling,
) -> LackingCopies<'a> {
    LackingCopies {
        destinations,
        download_episodes: state.config.read().await.library.download_episodes,
        now: Utc::now(),
        revisit: Revisit::Fill(filling),
    }
}

/// Reads each destination's filter as it stands now.
///
/// # Errors
///
/// Returns an error when a stored filter cannot be read.
async fn read_filters(
    library: &bookclerk_library::LibraryStore,
    destinations: &mut bookclerk_acquire::AcquireDestinations,
) -> anyhow::Result<()> {
    let ids: Vec<String> = destinations
        .items
        .iter()
        .map(|dest| dest.id.as_str().to_owned())
        .collect();
    let filters =
        bookclerk_control_plane::destination_filters(library, ids.iter().map(String::as_str))
            .await?;
    destinations.set_filters(&filters);
    Ok(())
}

/// Ends the job when it was cancelled.
///
/// # Errors
///
/// Returns an error when it was.
async fn stop_when_cancelled(
    library: &bookclerk_library::LibraryStore,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<()> {
    let Some(ctx) = ctx else { return Ok(()) };
    if ctx.is_cancelled()
        || library
            .job_cancel_requested(&ctx.fence.job_id)
            .await
            .unwrap_or(false)
    {
        anyhow::bail!("fill cancelled");
    }
    Ok(())
}

/// Gives the destinations that lack `book` their copy, under the node's
/// work lock.
///
/// The title is looked at again under the lock, since an acquire, or the
/// visit to another holding of the same edition, may have written the copy
/// meanwhile.
///
/// # Errors
///
/// Returns an error when a read or write of the library fails or the job
/// lost its lease fence. A copy that could not be made is an outcome.
async fn fill_title(
    state: &AppState,
    destinations: &mut bookclerk_acquire::AcquireDestinations,
    book: &AcquireTitle,
    filling: Filling,
    ctx: Option<&JobExecCtx>,
    walk: &FillWalk,
) -> anyhow::Result<FillOutcome> {
    let _guard = state.work_lock.lock().await;
    let library = state.library.read().await.clone();
    // The job may have been cancelled while another one held the lock.
    stop_when_cancelled(&library, ctx).await?;
    let Some(book) = library
        .title_of_holding(&book.holding_id)
        .await?
        .filter(|now| now.status == AcquireStatus::Acquired)
    else {
        return Ok(FillOutcome::default());
    };
    read_filters(&library, destinations).await?;
    if !lacks_a_copy(state, &library, destinations, &book, filling).await? {
        return Ok(FillOutcome::default());
    }
    if let Some(ctx) = ctx {
        let progress = format!("filled {}; copying {}", walk.filled, book.title);
        if !library
            .set_job_progress(&ctx.fence, &progress)
            .await
            .unwrap_or(false)
        {
            ctx.request_cancel();
            anyhow::bail!("fill cancelled (lease fence lost)");
        }
    }
    let store = if book.downloadable() {
        bookclerk_acquire::StoreAccess::NotThisRun
    } else {
        bookclerk_acquire::StoreAccess::Ended
    };
    copies_only_destinations(destinations, store);
    let edition = std::slice::from_ref(&book.edition_id);
    let before = library.copies_of_editions(edition).await?;
    let mut req = stored_title_request(state, &library, destinations, &book, ctx).await?;
    req.filling = Some(filling);
    if book.held_by_branch() {
        // Another copy of a branch's delivery stays known as that.
        req.record_as = library.delivery_writer(&book.edition_id).await?;
    }
    let source = NoStoreFetch {
        plugin_key: book.plugin_key.clone(),
    };
    // Only the title's recorded and planned names are looked at: a listing of
    // the whole destination for every book would grow with each one copied.
    let mut names = bookclerk_acquire::StorageIndex::for_named_acquire();
    let result = acquire_book_indexed(&library, destinations, req, Some(&mut names), &source).await;
    let after = library.copies_of_editions(edition).await?;
    let filled = after.iter().any(|copy| {
        copy.state == bookclerk_library::CopyState::Stored
            && !before.iter().any(|old| {
                old.state == copy.state
                    && old.destination == copy.destination
                    && old.storage_key == copy.storage_key
            })
    });
    let failed = result.is_err()
        || !filled
        || lacks_a_copy(state, &library, destinations, &book, filling).await?;
    match &result {
        Ok(result) => {
            info!(asin = %book.asin_or_isbn(), written = result.written_keys.len(), failed, "fill visited a title");
        }
        Err(err) => {
            warn!(asin = %book.asin_or_isbn(), error = %err, "fill could not copy a title");
        }
    }
    if filled {
        notify_integrations(state).await;
    }
    Ok(FillOutcome { filled, failed })
}

/// True when a destination whose filter takes `book` lacks a copy of it
/// ([`titles_lacking_copies`]).
///
/// # Errors
///
/// Returns the read error.
async fn lacks_a_copy(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    destinations: &bookclerk_acquire::AcquireDestinations,
    book: &AcquireTitle,
    filling: Filling,
) -> bookclerk_library::Result<bool> {
    let lacking = lacking_copies(state, destinations, filling).await;
    Ok(!titles_lacking_copies(library, &[book], &lacking)
        .await?
        .is_empty())
}

#[cfg(test)]
#[path = "jobs_fill_tests.rs"]
mod tests;
