//! The `edition_match` job: matches held editions with the plugins that know
//! ASINs, metadata providers and storefronts alike
//! ([`bookclerk_discover::match_editions`]), so an uploaded book gets its
//! ASIN and missing details without a store scan, and a library without a
//! store account uses its plugins at all.
//!
//! A finished ingest batch queues a match of the editions it stored. A
//! store scan queues one of the whole library, and so does a sweep: once
//! after the daemon starts, when the node's plugins change, and once a
//! day for the retries that came due.
//!
//! A job runs a turn at a time and gives its place to other jobs between
//! turns, which also keeps the plugins' request rate low.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bookclerk_control_plane::{
    any_deployed_on_database_node, batch_members, IngestBatchId, MemberOutcome,
};
use bookclerk_discover::{match_editions, EditionMatchOptions, EditionMatchScope, MatchedEdition};
use bookclerk_enrich::MetadataProviders as _;
use bookclerk_integrations::IntegrationRegistry;
use bookclerk_library::{EnqueueJobSpec, JobKind, JobPayload, JobTrigger, LibraryStore};
use bookclerk_source::ContentSource;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::{
    admit, job_cancelled, metadata_provider_keys, queue_limits, starts_too_soon, AdmitJob,
    JOB_SUSPENDED_DETAIL_PREFIX,
};

/// How often the sweep looks whether a match of the library is due.
#[doc(hidden)]
pub const MATCH_SWEEP: Duration = Duration::from_secs(10 * 60);

/// Longest time between two matches of the library the sweep admits. One
/// where nothing is due only reads the library.
const MATCH_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Editions asked about in one turn.
const TURN_EDITIONS: usize = 25;

/// How long a job steps aside between turns.
const TURN_PAUSE: chrono::Duration = chrono::Duration::seconds(60);

/// Most times a job steps aside on a node that runs no provider, so one
/// that does can take it.
const MAX_HANDOVERS: usize = 10;

/// Most pauses in a row a job waits out for a plugin that answers nothing
/// in between.
const MAX_PAUSES: usize = 5;

/// Version of [`MatchPlace`] as a job checkpoint.
const MATCH_PLACE_VERSION: u32 = 1;

/// How far a match got: its checkpoint between turns.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct MatchPlace {
    /// The plugins asked so far. Others may know the editions these did
    /// not, so the match starts over when they change.
    plugins: Vec<String>,
    /// The last edition dealt with; `None` before the first.
    after: Option<String>,
    /// Editions asked about so far.
    asked: usize,
    /// Editions that got their ASIN.
    matched: usize,
    /// Editions that got a missing detail.
    filled: usize,
    /// Times in a row a node without providers passed the job on.
    handovers: usize,
    /// Times in a row a plugin asked for a pause before it answered about
    /// any edition.
    pauses: usize,
    /// Turns of this pass over the scope that ended before its end.
    turns: usize,
    /// Editions of this pass some plugin answered about.
    answered: usize,
}

impl MatchPlace {
    /// Where the job `ctx` belongs to left off; the start without one.
    fn resumed(ctx: Option<&JobExecCtx>) -> Self {
        ctx.and_then(|ctx| ctx.checkpoint.as_ref())
            .filter(|checkpoint| checkpoint.schema_version == MATCH_PLACE_VERSION)
            .and_then(|checkpoint| serde_json::from_str(&checkpoint.json).ok())
            .unwrap_or_default()
    }

    /// The place as a job checkpoint.
    ///
    /// # Errors
    ///
    /// Returns the encoder's error.
    fn checkpoint(&self) -> serde_json::Result<bookclerk_plugin_abi::JobCheckpoint> {
        Ok(bookclerk_plugin_abi::JobCheckpoint {
            schema_version: MATCH_PLACE_VERSION,
            json: serde_json::to_string(self)?,
        })
    }

    /// The one-line summary for the job row.
    fn summary(&self) -> String {
        format!(
            "asked about {} edition(s): {} matched to an ASIN, {} given missing details",
            self.asked, self.matched, self.filled
        )
    }
}

/// The storefronts on this node a match asks for ASINs: none with
/// `library.match_editions` off, since a storefront fills no gaps.
async fn asin_stores_here(state: &AppState) -> Vec<Arc<dyn ContentSource>> {
    if !state.config.read().await.library.match_editions {
        return Vec::new();
    }
    bookclerk_enrich::asin_stores(&*state.sources.read().await)
}

/// What a match on this node asks, in a fixed order: the metadata providers'
/// keys and, marked `store:`, the storefronts'. A plugin that is both counts
/// twice, because it answers other questions as each.
fn asked_keys(providers: &IntegrationRegistry, stores: &[Arc<dyn ContentSource>]) -> Vec<String> {
    let mut keys = providers.provider_keys();
    keys.extend(
        stores
            .iter()
            .map(|store| format!("store:{}", store.plugin_key())),
    );
    keys.sort();
    keys
}

/// Whether a match has a plugin to ask: one on this node, or a metadata
/// provider deployed on another node that can take the job.
/// One that is only installed answers nobody. A storefront on another node
/// is not looked for; that node's own daily match asks it.
async fn has_plugin_to_ask(state: &AppState, library: &LibraryStore) -> bool {
    !asin_stores_here(state).await.is_empty() || has_provider(state, library).await
}

/// Whether a metadata provider runs here or is deployed on another node that
/// can take the job.
/// One that is only installed answers nobody.
async fn has_provider(state: &AppState, library: &LibraryStore) -> bool {
    if !state.integrations.read().await.provider_keys().is_empty() {
        return true;
    }
    let installed = metadata_provider_keys(state).await;
    any_deployed_on_database_node(library, &installed)
        .await
        .unwrap_or_else(|err| {
            warn!(error = %err, "could not read where the metadata providers are deployed");
            false
        })
}

/// Admits a match of the editions `batch` stored, or of the whole library,
/// to run at `not_before` or, without one, as soon as a node is free.
///
/// # Errors
///
/// Returns the admission error.
async fn enqueue_edition_match(
    state: &AppState,
    batch: Option<&IngestBatchId>,
    not_before: Option<DateTime<Utc>>,
) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::EditionMatch,
            payload: JobPayload {
                trigger: JobTrigger::Scheduler,
                ingest_batch: batch.map(|id| id.as_str().to_owned()),
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts,
            max_pending,
            run_after: not_before,
        },
    )
    .await
}

/// The editions `batch` stored.
///
/// # Errors
///
/// Returns an error when the batch's members cannot be read.
async fn batch_editions(
    library: &LibraryStore,
    batch: &IngestBatchId,
) -> bookclerk_library::Result<Vec<String>> {
    let mut editions: Vec<String> = batch_members(library, batch)
        .await?
        .into_iter()
        .filter(|member| {
            matches!(
                member.outcome,
                MemberOutcome::Matched | MemberOutcome::NeedsReview
            )
        })
        .filter_map(|member| member.edition_id)
        .collect();
    editions.sort();
    editions.dedup();
    Ok(editions)
}

/// Queues a match of the editions a finished ingest batch stored, when it
/// stored any and there is a plugin to ask. Best effort: the books
/// are stored either way, and the daily match covers them too.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `library` - The library the batch lives in.
/// * `batch` - The finished batch.
pub(crate) async fn queue_batch_match(
    state: &AppState,
    library: &LibraryStore,
    batch: &IngestBatchId,
) {
    if !has_plugin_to_ask(state, library).await {
        return;
    }
    let queued = match batch_editions(library, batch).await {
        Ok(editions) if editions.is_empty() => return,
        Ok(_) => enqueue_edition_match(state, Some(batch), None).await,
        Err(err) => Err(err.into()),
    };
    log_unqueued(queued);
}

/// Queues a match of the whole library after a store scan, when there is a
/// plugin to ask. Best effort: the daily match covers what this one would
/// have.
#[doc(hidden)]
pub async fn queue_library_match(state: &AppState) {
    if has_plugin_to_ask(state, &state.library_snapshot().await).await {
        log_unqueued(enqueue_edition_match(state, None, None).await);
    }
}

/// Logs a match that could not be queued.
fn log_unqueued(queued: anyhow::Result<AdmitJob>) {
    match queued {
        Ok(AdmitJob::Created(_) | AdmitJob::Duplicate(_)) => {}
        Ok(AdmitJob::QueueFull) => warn!("job queue is full; edition match not queued"),
        Err(err) => warn!(error = %err, "could not queue the edition match"),
    }
}

/// When this node last admitted a match of the library, and for which
/// plugins.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct MatchSweep {
    /// The plugins asked here ([`asked_keys`]) and the time of the last
    /// admission.
    last: Option<(Vec<String>, Instant)>,
}

impl MatchSweep {
    /// Admits a match of the library when none was admitted yet, the
    /// plugins it asks on this node changed, or the last one is a day old.
    ///
    /// # Arguments
    ///
    /// * `state` - The daemon.
    /// * `now` - The time of the pass.
    ///
    /// # Returns
    ///
    /// Whether a match was admitted.
    ///
    /// # Errors
    ///
    /// Returns the admission error; the next pass tries again.
    #[doc(hidden)]
    pub async fn pass(&mut self, state: &AppState, now: Instant) -> anyhow::Result<bool> {
        let stores = asin_stores_here(state).await;
        let keys = asked_keys(&*state.integrations.read().await, &stores);
        if keys.is_empty() {
            self.last = None;
            return Ok(false);
        }
        let current = self.last.as_ref().is_some_and(|(asked, at)| {
            *asked == keys && now.saturating_duration_since(*at) < MATCH_INTERVAL
        });
        if current {
            return Ok(false);
        }
        match enqueue_edition_match(state, None, None).await? {
            AdmitJob::Created(_) => {
                self.last = Some((keys, now));
                Ok(true)
            }
            // The one there may be in its last turn, so the next pass looks
            // again.
            AdmitJob::Duplicate(_) | AdmitJob::QueueFull => Ok(false),
        }
    }
}

/// Runs an `edition_match` job until its editions are done, stepping aside
/// between turns.
///
/// An uploaded edition that gets its ASIN also gets a `chapter_align` job,
/// as an upload whose tags name the ASIN does.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `payload` - The job's payload; [`JobPayload::ingest_batch`] limits the
///   match to one batch's editions.
/// * `ctx` - The claim, for cancellation and the checkpoint. Without one
///   every turn runs in this call.
///
/// # Returns
///
/// A one-line summary for the job row. A job whose turn found every
/// plugin down ends there; the daily match asks again. On a node that
/// runs no provider while the library has one installed, the job steps aside
/// a few times for another node to take it.
///
/// # Errors
///
/// Fails when the job is cancelled, the batch id is malformed, or the
/// library cannot be read or written.
#[doc(hidden)]
pub async fn run_edition_match(
    state: &AppState,
    payload: &JobPayload,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let library = state.library_snapshot().await;
    let editions = match payload.ingest_batch.as_deref() {
        Some(raw) => {
            let batch = IngestBatchId::parse(raw)
                .ok_or_else(|| anyhow::anyhow!("malformed ingest batch id"))?;
            Some(batch_editions(&library, &batch).await?)
        }
        None => None,
    };
    let scope = match &editions {
        Some(editions) => EditionMatchScope::Editions(editions),
        None => EditionMatchScope::Library,
    };
    let opts = {
        let settings = &state.config.read().await.library;
        EditionMatchOptions::paced(
            settings
                .match_editions
                .then_some(settings.enrich_min_confidence),
            TURN_EDITIONS,
        )
    };
    let mut place = MatchPlace::resumed(ctx);
    loop {
        if job_cancelled(ctx, &library).await {
            anyhow::bail!("cancelled");
        }
        // Cloned so the lock is not held across provider calls.
        let providers = state.integrations.read().await.clone();
        let stores = asin_stores_here(state).await;
        let keys = asked_keys(&providers, &stores);
        if providers.provider_keys().is_empty() {
            // A node with a provider does more for these books than the
            // storefronts here, so it gets the first chance. Later turns
            // here do not wait for it again.
            place.handovers = place.handovers.saturating_add(1);
            let elsewhere = place.handovers <= MAX_HANDOVERS && has_provider(state, &library).await;
            if let Some(ctx) = ctx.filter(|_| elsewhere) {
                return step_aside(&library, ctx, &place, TURN_PAUSE).await;
            }
            if stores.is_empty() {
                return Ok(format!("{}; no plugin to ask runs here", place.summary()));
            }
        } else {
            place.handovers = 0;
        }
        if place.plugins != keys {
            place.plugins = keys;
            place.after = None;
        }
        let turn = match_editions(
            &library,
            &stores,
            &providers,
            &opts,
            scope,
            place.after.as_deref(),
            &|| ctx.is_some_and(JobExecCtx::is_cancelled),
        )
        .await;
        place.asked += turn.asked;
        place.matched += turn.matched.len();
        place.filled += turn.filled;
        // An edition a pause ended is not in `asked`, even when one plugin
        // answered about it.
        place.answered += turn
            .asked
            .saturating_sub(turn.unanswered)
            .max(turn.matched.len())
            .max(turn.filled);
        align_matched(state, &turn.matched).await;
        if let Some(err) = turn.failure {
            return Err(err.into());
        }
        if ctx.is_some_and(JobExecCtx::is_cancelled) {
            anyhow::bail!("cancelled");
        }
        let Some(next) = turn.next else {
            if place.turns == 0 || place.answered == 0 {
                return Ok(place.summary());
            }
            // Books may have come in behind the place meanwhile, and a
            // batch's paused job counts on this one for its own. Another
            // pass only reads what was answered about already, so a pass
            // without a new answer is the last one.
            place.turns = 0;
            place.answered = 0;
            place.after = None;
            continue;
        };
        if turn.silent {
            return Ok(format!("{}; no plugin answers now", place.summary()));
        }
        place.after = Some(next);
        place.turns += 1;
        let mut wait = TURN_PAUSE;
        match turn.pause {
            Some(pause) => {
                let moved = turn.asked > 0 || turn.filled > 0 || !turn.matched.is_empty();
                place.pauses = if moved { 1 } else { place.pauses + 1 };
                if place.pauses > MAX_PAUSES || ctx.is_none() {
                    return Ok(format!("{}; a plugin asked for a pause", place.summary()));
                }
                wait = wait.max(chrono::Duration::from_std(pause).unwrap_or(wait));
                // One job waits for the library, rather than one per batch,
                // each holding a place in the queue. One that is past these
                // books makes another pass at its end, except when it runs
                // now: that may be its last turn. Then, and when the queue
                // has no room, the batch waits for itself.
                if payload.ingest_batch.is_some() {
                    match enqueue_edition_match(state, None, Some(Utc::now() + wait)).await {
                        Ok(queued) if !starts_too_soon(&library, &queued).await? => {
                            return Ok(format!(
                                "{}; a plugin asked for a pause, so the match of \
                                 the whole library goes on",
                                place.summary()
                            ));
                        }
                        queued => log_unqueued(queued),
                    }
                }
            }
            None => place.pauses = 0,
        }
        if let Some(ctx) = ctx {
            return step_aside(&library, ctx, &place, wait).await;
        }
    }
}

/// Parks the job at `place` for `wait`.
///
/// # Returns
///
/// The detail for the job row.
///
/// # Errors
///
/// Fails when the claim is no longer this node's or the write fails.
async fn step_aside(
    library: &LibraryStore,
    ctx: &JobExecCtx,
    place: &MatchPlace,
    wait: chrono::Duration,
) -> anyhow::Result<String> {
    let wake = Utc::now() + wait;
    anyhow::ensure!(
        library
            .suspend_job(&ctx.fence, &place.checkpoint()?, wake)
            .await?,
        "the edition match lost its lease fence"
    );
    Ok(format!(
        "{JOB_SUSPENDED_DETAIL_PREFIX}{} ({} so far)",
        wake.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        place.summary()
    ))
}

/// Queues a chapter alignment for the uploaded ones among `matched`, as an
/// upload whose tags name its ASIN gets one.
#[doc(hidden)]
pub async fn align_matched(state: &AppState, matched: &[MatchedEdition]) {
    for matched in matched.iter().filter(|matched| matched.imported) {
        align_chapters(state, &matched.edition_id).await;
    }
}

/// Queues the alignment of a provider's chapters to the stored copy of an
/// uploaded edition that just got its ASIN. Best effort: an Administrator
/// can ask for it from the edition's chapters.
async fn align_chapters(state: &AppState, edition_id: &str) {
    let queued =
        crate::chapter_align::enqueue_chapter_align(state, edition_id, JobTrigger::Scheduler).await;
    match queued {
        Ok(AdmitJob::Created(_) | AdmitJob::Duplicate(_)) => {}
        Ok(AdmitJob::QueueFull) => {
            warn!(edition = %edition_id, "job queue is full; chapter alignment not queued");
        }
        Err(err) => {
            warn!(edition = %edition_id, error = %err, "could not queue the chapter alignment");
        }
    }
}
