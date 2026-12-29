//! Catalog fill: list the series and people of the books the library holds
//! or wishes for, through each storefront that lists them, so their pages
//! show every book the stores sell and the stores' own text.
//!
//! A held or wished book makes a `store_entities` row for each store id of
//! its series and people (`want_works`): when a holding is added or a
//! wish opens (through Discover's event consumer, `on_event`), and in a
//! weekly pass over the whole library ([`spawn_fill_loop`]), which also
//! lists every followed series and person again. Each storefront
//! instance has one `catalog_fill` job at a time, its slow lane
//! (`enqueue_catalog_fill`): the job lists the store's due ids one after
//! another, pools every book, records what the store said, and keeps the
//! store within `discovery.catalog_fill_daily_calls` listing calls a day.
//! The held and wished listings themselves are due too, at stores that
//! answer related lists: one call reads a listing's related titles.
//! See `docs/internals/discovery.md`, *Catalog fill*.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use bookclerk_library::{
    DomainEventRecord, EnqueueJobSpec, JobKind, JobPayload, JobResourceClass, JobTrigger,
    LibraryStore, StoreEntityKey, StoreEntityKindKey, HOLDING_ADDED, WISHLIST_ADDED,
    WISHLIST_UPDATED,
};
use bookclerk_source::{ContentSource, EntityKind};
use chrono::Utc;
use serde::Deserialize;
use tracing::{debug, info, warn, Instrument as _};

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};

/// How long a listing stays current; an older one is listed again.
pub(crate) const FILL_STALE: chrono::Duration = chrono::Duration::days(30);

/// Store ids one job reads at a time.
const TARGETS_PER_READ: u64 = 20;

/// Most store ids one job lists; the next trigger continues.
const TARGETS_PER_RUN: usize = 200;

/// Most store ids one run tries without a listing before it ends, which
/// also keeps [`FillTurn`] within a checkpoint's size.
const PASSED_PER_RUN: usize = 50;

/// Pause between two listings of one store, so a fill never bursts.
const FILL_PAUSE: Duration = Duration::from_secs(1);

/// How long a fill queued by an event waits, so the holdings of one scan
/// fold into one job per store.
const EVENT_DEBOUNCE: Duration = Duration::from_secs(60);

/// How often the fill loop looks for due ids and runs the weekly pass.
const FILL_CHECK: Duration = Duration::from_secs(6 * 60 * 60);

/// How often every held and wished book is looked at again.
const FULL_PASS: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Holdings read at a time by the weekly pass.
const PASS_PAGE: u64 = 500;

/// Most open wishes the weekly pass reads.
const PASS_WISHES: u64 = 10_000;

/// Claim priority of a fill nobody waits for, below the default 0: the
/// shelves and lists people look at are worked out before the catalog grows.
/// With one worker, a fill of a large library just scanned would otherwise
/// hold them back for many minutes.
const FILL_PRIORITY: i64 = -5;

/// Version of [`FillTurn`] as a job checkpoint.
const FILL_TURN_VERSION: u32 = 1;

/// What a `catalog_fill` job that gave its worker up had done: its
/// checkpoint while it is parked.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
struct FillTurn {
    /// Store ids listed so far, of [`TARGETS_PER_RUN`].
    listed: usize,
    /// Books pooled so far.
    books: usize,
    /// Ids tried without a listing: they stay due, and are not tried twice
    /// in one run.
    passed: Vec<StoreEntityKey>,
}

impl FillTurn {
    /// The turn `ctx` carries from a parked job, or a new one.
    fn of(ctx: Option<&JobExecCtx>) -> Self {
        ctx.and_then(|ctx| ctx.checkpoint.as_ref())
            .filter(|checkpoint| checkpoint.schema_version == FILL_TURN_VERSION)
            .and_then(|checkpoint| serde_json::from_str(&checkpoint.json).ok())
            .unwrap_or_default()
    }

    /// Parks the job when another one waits for its worker, or for its
    /// store: a store runs one job at a time.
    ///
    /// # Returns
    ///
    /// The job's summary when it was parked; `None` to go on.
    ///
    /// # Errors
    ///
    /// Returns a store or encoding error, or an error when the claim lost
    /// its fence.
    async fn give_way(
        &self,
        library: &LibraryStore,
        ctx: Option<&JobExecCtx>,
    ) -> anyhow::Result<Option<String>> {
        let Some(ctx) = ctx else { return Ok(None) };
        if !library
            .job_waits_above(JobResourceClass::Network, &ctx.fence.job_id)
            .await?
        {
            return Ok(None);
        }
        let checkpoint = bookclerk_plugin_abi::JobCheckpoint {
            schema_version: FILL_TURN_VERSION,
            json: serde_json::to_string(&self)?,
        };
        let wake = Utc::now() + chrono::Duration::from_std(FILL_PAUSE)?;
        anyhow::ensure!(
            library.suspend_job(&ctx.fence, &checkpoint, wake).await?,
            "catalog fill lost its fence"
        );
        Ok(Some(format!(
            "{}{} (listed {} so far, other jobs take a turn)",
            crate::jobs::JOB_SUSPENDED_DETAIL_PREFIX,
            wake.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            self.listed
        )))
    }
}

/// The claim priority of a fill queued by `trigger`: one a page someone
/// opened asked for goes with everything else people wait for.
fn fill_priority(trigger: JobTrigger) -> i64 {
    match trigger {
        JobTrigger::Api => 0,
        JobTrigger::Scheduler => FILL_PRIORITY,
    }
}

/// The local storefronts that list series or people, or answer related
/// lists, with the kinds each lists.
async fn listing_sources(
    state: &AppState,
) -> Vec<(Arc<dyn ContentSource>, Vec<StoreEntityKindKey>)> {
    state
        .sources
        .read()
        .await
        .all()
        .into_iter()
        .filter_map(|source| {
            let mut kinds: Vec<StoreEntityKindKey> = [EntityKind::Series, EntityKind::Contributor]
                .into_iter()
                .filter(|kind| source.answers_entity_listing(*kind))
                .map(StoreEntityKindKey::from)
                .collect();
            if source.answers_related_listing() {
                kinds.push(StoreEntityKindKey::Related);
            }
            (!kinds.is_empty() && source.plugin_instance_id().is_some()).then_some((source, kinds))
        })
        .collect()
}

/// Admits the catalog fill of one storefront instance, claimable after
/// `delay`; a fill already queued or running for it takes the new ids.
///
/// # Errors
///
/// Returns the admission error.
pub(crate) async fn enqueue_catalog_fill(
    state: &AppState,
    plugin_key: &str,
    instance_id: &str,
    trigger: JobTrigger,
    delay: Duration,
) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    let priority = fill_priority(trigger);
    let run_after = (!delay.is_zero())
        .then(|| chrono::Duration::from_std(delay).ok())
        .flatten()
        .map(|d| Utc::now() + d);
    let admitted = admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::CatalogFill,
            payload: JobPayload {
                trigger,
                plugin_instance_id: Some(instance_id.to_string()),
                plugin_id: Some(plugin_key.to_string()),
                ..JobPayload::default()
            },
            priority,
            max_attempts,
            max_pending,
            run_after,
        },
    )
    .await?;
    // A page someone opened does not wait behind the rest of the queue
    // because a fill nobody waits for was queued first.
    if let (JobTrigger::Api, AdmitJob::Duplicate(id)) = (trigger, &admitted) {
        state
            .library_snapshot()
            .await
            .raise_job_priority(id, priority)
            .await?;
    }
    Ok(admitted)
}

/// Makes the store-id rows of `works` and queues a fill for each local
/// storefront whose ids they carry.
///
/// # Errors
///
/// Returns the library or admission error.
pub(crate) async fn want_works(
    state: &AppState,
    library: &LibraryStore,
    works: &[String],
    trigger: JobTrigger,
    delay: Duration,
) -> anyhow::Result<usize> {
    if state.config.read().await.discovery.catalog_fill_daily_calls == 0 {
        return Ok(0);
    }
    let schemes = library
        .want_store_entities_for_works(works, Utc::now())
        .await?;
    queue_fills(state, &schemes, trigger, delay).await
}

/// How long a series or person page's store text stays current: opening
/// a page whose text is older (or missing) lists it again.
pub(crate) const PAGE_STALE: chrono::Duration = chrono::Duration::days(7);

/// Wants the store ids of a series or person page listed when their text
/// is missing or older than [`PAGE_STALE`], and queues a fill at once for
/// each store with one due. Best effort: a failure is logged and the page
/// answers with what is stored.
///
/// # Arguments
///
/// * `state` - Daemon state.
/// * `library` - The library the page read.
/// * `keys` - The page's store ids.
///
/// # Returns
///
/// True when a fill was queued (or one was already waiting), so the page
/// says it is filling.
pub(crate) async fn want_page_entities(
    state: &AppState,
    library: &LibraryStore,
    keys: &[bookclerk_library::StoreEntityKey],
) -> bool {
    let cap = u64::from(state.config.read().await.discovery.catalog_fill_daily_calls);
    if keys.is_empty() || cap == 0 {
        return false;
    }
    let now = Utc::now();
    // A store whose daily calls are spent would run a fill that lists
    // nothing, and its end would make the page read and queue again: such
    // a store waits for tomorrow's budget, and the page doesn't say
    // filling. Its ids are not marked as wanted either, so their stored
    // text stays on the page until a fill can replace it.
    let day = now.format("%Y-%m-%d").to_string();
    let mut fundable = BTreeSet::new();
    let stores: BTreeSet<&str> = keys.iter().map(|k| k.scheme.as_str()).collect();
    for scheme in stores {
        match library.catalog_fill_calls_on(scheme, &day).await {
            Ok(used) if can_start_target(cap, used) => {
                fundable.insert(scheme.to_string());
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(error = %err, scheme, "a store's fill budget could not be read");
            }
        }
    }
    let keys: Vec<bookclerk_library::StoreEntityKey> = keys
        .iter()
        .filter(|k| fundable.contains(&k.scheme))
        .cloned()
        .collect();
    if keys.is_empty() {
        return false;
    }
    let schemes = match library
        .refresh_store_entities(&keys, now, now - PAGE_STALE)
        .await
    {
        Ok(schemes) => schemes,
        Err(err) => {
            tracing::warn!(error = %err, "a page's store ids could not be wanted");
            return false;
        }
    };
    if schemes.is_empty() {
        return false;
    }
    match queue_fills(state, &schemes, JobTrigger::Api, Duration::ZERO).await {
        Ok(queued) => queued > 0,
        Err(err) => {
            tracing::warn!(error = %err, "a page's catalog fill could not be queued");
            false
        }
    }
}

/// Whether a store with `used` of its `cap` daily calls spent can start
/// another target: it needs calls enough to list one whole (or the whole
/// cap, when that is less).
fn can_start_target(cap: u64, used: u64) -> bool {
    let remaining = cap.saturating_sub(used);
    remaining > 0 && remaining >= cap.min(u64::from(bookclerk_discover::MAX_FILL_PAGES))
}

/// Queues a fill for each local listing storefront whose plugin key is in
/// `schemes`.
///
/// # Returns
///
/// How many fills were admitted (or folded into one already queued).
///
/// # Errors
///
/// Returns the admission error.
async fn queue_fills(
    state: &AppState,
    schemes: &BTreeSet<String>,
    trigger: JobTrigger,
    delay: Duration,
) -> anyhow::Result<usize> {
    let mut queued = 0;
    for (source, _) in listing_sources(state).await {
        if !schemes.contains(source.plugin_key()) {
            continue;
        }
        if let Some(instance) = source.plugin_instance_id() {
            enqueue_catalog_fill(state, source.plugin_key(), instance, trigger, delay).await?;
            queued += 1;
        }
    }
    Ok(queued)
}

/// The part of a `holding_added` payload the fill reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HoldingPayload {
    /// The listing now held.
    listing_id: String,
}

/// The part of a `wishlist_*` payload the fill reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WishPayload {
    /// The wish's uuid.
    request_id: String,
}

/// Wants the series and people of the book an event names: a holding
/// added, or a wish opened. Best effort: a failure is logged and the
/// weekly pass covers the book.
///
/// # Arguments
///
/// * `state` - Daemon state.
/// * `library` - Open library store.
/// * `event` - A taste event Discover's consumer received.
pub(crate) async fn on_event(state: &AppState, library: &LibraryStore, event: &DomainEventRecord) {
    let works = match event_works(library, event, state.taste_jobs.take_held()).await {
        Ok(works) => works,
        Err(err) => {
            debug!(event_id = %event.id, error = %err, "catalog fill skipped an event");
            return;
        }
    };
    if works.is_empty() {
        return;
    }
    if let Err(err) = want_works(
        state,
        library,
        &works,
        JobTrigger::Scheduler,
        EVENT_DEBOUNCE,
    )
    .await
    {
        warn!(event_id = %event.id, error = %err, "catalog fill not queued for an event");
    }
}

/// Notes the listing a `holding_added` event names, for the next event or
/// fill to want its series and people together with the others noted. Lost
/// with the process: the next check of the fill loop then covers the book.
pub(crate) fn note_holding(state: &AppState, event: &DomainEventRecord) {
    if event.event_type != HOLDING_ADDED {
        return;
    }
    match serde_json::from_str::<HoldingPayload>(&event.payload) {
        Ok(holding) => state.taste_jobs.hold(holding.listing_id),
        Err(err) => debug!(event_id = %event.id, error = %err, "catalog fill skipped an event"),
    }
}

/// Wants the series and people of the holdings noted since the last event
/// that wanted any ([`note_holding`]). Best effort: a failure is logged.
async fn want_noted(state: &AppState, library: &LibraryStore) {
    let held = state.taste_jobs.take_held();
    if held.is_empty() {
        return;
    }
    let wanted = async {
        let works = library.works_of_listings(&held).await?;
        want_works(
            state,
            library,
            &works,
            JobTrigger::Scheduler,
            EVENT_DEBOUNCE,
        )
        .await
    };
    if let Err(err) = wanted.await {
        warn!(error = %err, "the holdings noted for a catalog fill were not wanted");
    }
}

/// The works an event's book belongs to: none for an event that names no
/// held or newly wished book.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `event` - The event.
/// * `held` - Listings noted before it ([`note_holding`]), looked up with
///   its own.
///
/// # Errors
///
/// Returns a decode or library error.
async fn event_works(
    library: &LibraryStore,
    event: &DomainEventRecord,
    mut held: Vec<String>,
) -> anyhow::Result<Vec<String>> {
    let mut works = match event.event_type.as_str() {
        HOLDING_ADDED => {
            let p: HoldingPayload = serde_json::from_str(&event.payload)?;
            held.push(p.listing_id);
            Vec::new()
        }
        WISHLIST_ADDED | WISHLIST_UPDATED => {
            let p: WishPayload = serde_json::from_str(&event.payload)?;
            library
                .get_title_request_by_uuid(&p.request_id)
                .await?
                .map(|row| row.work_id)
                .filter(|w| !w.is_empty())
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    };
    if !held.is_empty() {
        works.extend(library.works_of_listings(&held).await?);
    }
    Ok(works)
}

/// Runs a `catalog_fill` job: lists the due store ids of the job's
/// storefront instance, one at a time, until none is due, the store's
/// daily calls are spent, the store asks to slow down or
/// [`TARGETS_PER_RUN`] were listed. It gives its worker up between two ids
/// while a more urgent job waits, and goes on where it stopped.
///
/// # Errors
///
/// Returns a library error or a cancellation; a store's failure on one id
/// is logged and the next id is tried.
#[doc(hidden)]
pub async fn run_catalog_fill(
    state: &Arc<AppState>,
    payload: &JobPayload,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let Some(instance) = payload.plugin_instance_id.as_deref() else {
        return Ok(String::from("no storefront instance named"));
    };
    let Some((source, kinds)) = listing_sources(state)
        .await
        .into_iter()
        .find(|(source, _)| source.plugin_instance_id() == Some(instance))
    else {
        // Routing sends the job where the instance runs; an instance no
        // longer served here, or no longer listing, has nothing to fill.
        return Ok(format!("instance={instance} lists nothing on this node"));
    };
    let cap = u64::from(state.config.read().await.discovery.catalog_fill_daily_calls);
    if cap == 0 {
        return Ok(format!("instance={instance} catalog fill off"));
    }
    let library = state.library_snapshot().await;
    let scheme = source.plugin_key().to_string();
    want_noted(state, &library).await;
    let mut turn = FillTurn::of(ctx);
    'run: while turn.listed < TARGETS_PER_RUN {
        let day = Utc::now().format("%Y-%m-%d").to_string();
        let used = library.catalog_fill_calls_on(&scheme, &day).await?;
        let mut remaining = cap.saturating_sub(used);
        if remaining == 0 {
            break;
        }
        let due = library
            .due_store_entities(&scheme, &kinds, Utc::now() - FILL_STALE, TARGETS_PER_READ)
            .await?;
        let due: Vec<_> = due
            .into_iter()
            .filter(|t| !turn.passed.contains(&t.key))
            .collect();
        if due.is_empty() {
            break;
        }
        for target in due {
            if job_cancelled(ctx, &library).await {
                anyhow::bail!("catalog fill cancelled after {} listing(s)", turn.listed);
            }
            // A target starts only with calls enough to list it whole
            // (or the whole cap, when that is less).
            if !can_start_target(cap, cap.saturating_sub(remaining))
                || turn.listed >= TARGETS_PER_RUN
                || turn.passed.len() >= PASSED_PER_RUN
            {
                break 'run;
            }
            let report =
                bookclerk_discover::fill_target(source.as_ref(), &library, &target, remaining)
                    .await;
            remaining = remaining.saturating_sub(report.calls);
            // New titles a follower may want to hear about, or a followed
            // series to wish for: queued for every target that pooled any,
            // so a later page that fails, or an error that ends the run,
            // does not leave them unchecked. A check already waiting takes
            // this one's place, and one already running gets a check after
            // it, so a long fill is covered to its end.
            if report.books > 0 {
                crate::follows::queue_check(state, crate::follows::CHECK_DEBOUNCE).await;
                // The pooled works need vectors before the radar and search
                // by meaning can read the model's space again.
                crate::embedding::embed_added_works(state).await;
            }
            library
                .add_catalog_fill_calls(&scheme, &day, report.calls)
                .await?;
            match report.end {
                bookclerk_discover::FillEnd::Listed(profile) => {
                    library
                        .record_store_entity_fill(&target.key, &profile, Utc::now())
                        .await?;
                    turn.listed += 1;
                    turn.books += report.books;
                }
                bookclerk_discover::FillEnd::RateLimited => {
                    info!(%scheme, "catalog fill paused: the store asked to slow down");
                    break 'run;
                }
                bookclerk_discover::FillEnd::Interrupted(profile) => {
                    // A cap below a whole listing can never list it whole:
                    // what it reached is the listing. Otherwise the id stays
                    // due and today's calls are spent.
                    if cap < u64::from(bookclerk_discover::MAX_FILL_PAGES) {
                        library
                            .record_store_entity_fill(&target.key, &profile, Utc::now())
                            .await?;
                        turn.listed += 1;
                        turn.books += report.books;
                    }
                    break 'run;
                }
                bookclerk_discover::FillEnd::OutOfCalls => break 'run,
                bookclerk_discover::FillEnd::Unsupported => {
                    // As for a failure below.
                    library.defer_store_entity(&target.key, Utc::now()).await?;
                    turn.passed.push(target.key.clone());
                }
                bookclerk_discover::FillEnd::Retired => {
                    library.forget_store_entity(&target.key).await?;
                }
                bookclerk_discover::FillEnd::Failed(err) => {
                    warn!(%scheme, id = %target.key.value, error = %err, "catalog fill of one store id failed");
                    // To the back of the queue, so ids that keep failing do
                    // not hold the front of every later read.
                    library.defer_store_entity(&target.key, Utc::now()).await?;
                    turn.passed.push(target.key.clone());
                }
            }
            if let Some(parked) = turn.give_way(&library, ctx).await? {
                return Ok(parked);
            }
            tokio::time::sleep(FILL_PAUSE).await;
        }
    }
    Ok(format!(
        "instance={instance} listed {} series, people or related lists, pooled {} book(s)",
        turn.listed, turn.books
    ))
}

/// Every [`FILL_CHECK`], queues a fill for each local listing storefront
/// with due ids, and every [`FULL_PASS`] first wants the series and people
/// of every held and wished book.
#[doc(hidden)]
pub fn spawn_fill_loop(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("scheduler.catalog_fill", async move {
        let mut last_pass: Option<tokio::time::Instant> = None;
        // A restart looks back over one check's worth of new holdings.
        let mut recent_since = Utc::now() - chrono::Duration::hours(6);
        loop {
            tokio::time::sleep(crate::job_worker::jittered_delay(FILL_CHECK)).await;
            fill_check(&state, &mut last_pass, &mut recent_since)
                .instrument(bookclerk_config::task::pass_span("scheduler.catalog_fill"))
                .await;
        }
    });
}

/// One check of [`spawn_fill_loop`]: the weekly pass when due, else a pass
/// over the holdings added since the last check, then a fill for each local
/// store with due ids.
///
/// The pass over new holdings catches a book whose store ids were written
/// after its `holding_added` event was handled (a scan writes credits and
/// store ids in batches after the holding).
async fn fill_check(
    state: &AppState,
    last_pass: &mut Option<tokio::time::Instant>,
    recent_since: &mut chrono::DateTime<Utc>,
) {
    if state.config.read().await.discovery.catalog_fill_daily_calls == 0 {
        return;
    }
    let library = state.library_snapshot().await;
    let started = Utc::now();
    if last_pass.is_none_or(|at| at.elapsed() >= FULL_PASS) {
        match full_pass(&library).await {
            Ok(works) => {
                info!(works, "catalog fill pass wanted held and wished books");
                *last_pass = Some(tokio::time::Instant::now());
                *recent_since = started;
            }
            Err(err) => warn!(error = %err, "catalog fill pass failed"),
        }
    } else {
        match recent_pass(&library, *recent_since).await {
            Ok(works) => {
                debug!(works, "catalog fill wanted newly held books");
                *recent_since = started;
            }
            Err(err) => warn!(error = %err, "catalog fill pass over new holdings failed"),
        }
    }
    if let Err(err) = queue_due(state, &library).await {
        warn!(error = %err, "catalog fill check failed");
    }
}

/// Wants the series and people of every held and wished book.
///
/// # Returns
///
/// How many works were looked at.
///
/// # Errors
///
/// Returns the library error.
async fn full_pass(library: &LibraryStore) -> anyhow::Result<usize> {
    let mut total = 0usize;
    let mut after: Option<String> = None;
    loop {
        let (works, next) = library.held_works_page(after.as_deref(), PASS_PAGE).await?;
        total += works.len();
        library
            .want_store_entities_for_works(&works, Utc::now())
            .await?;
        match next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    total += want_followed(library).await?;
    let wished = library.wished_works(PASS_WISHES).await?;
    total += wished.len();
    for chunk in wished.chunks(usize::try_from(PASS_PAGE).unwrap_or(500)) {
        library
            .want_store_entities_for_works(chunk, Utc::now())
            .await?;
    }
    Ok(total)
}

/// Wants the store ids of every followed series and person listed again
/// when their listing is older than [`PAGE_STALE`], so a follow hears of
/// new titles within a week.
///
/// # Returns
///
/// How many follows were looked at.
///
/// # Errors
///
/// Returns the library error.
async fn want_followed(library: &LibraryStore) -> anyhow::Result<usize> {
    let mut total = 0usize;
    let mut seen = BTreeSet::new();
    let mut after: Option<(String, String, String)> = None;
    loop {
        let page = library.follows_page(after.as_ref(), PASS_PAGE).await?;
        let Some(last) = page.last() else {
            break;
        };
        after = Some((
            last.subject_key.clone(),
            last.kind.as_str().to_string(),
            last.entity_id.clone(),
        ));
        total += page.len();
        let mut keys = Vec::new();
        for row in &page {
            // Many people follow one series: it is listed once.
            if !seen.insert((row.kind, row.entity_id.clone())) {
                continue;
            }
            if let Some(followed) = library.followed_works(row.kind, &row.entity_id).await? {
                keys.extend(followed.keys);
            }
        }
        let now = Utc::now();
        library
            .refresh_store_entities(&keys, now, now - PAGE_STALE)
            .await?;
        if u64::try_from(page.len()).unwrap_or(u64::MAX) < PASS_PAGE {
            break;
        }
    }
    Ok(total)
}

/// Wants the series and people of the books held since `since`.
///
/// # Returns
///
/// How many works were looked at.
///
/// # Errors
///
/// Returns the library error.
async fn recent_pass(
    library: &LibraryStore,
    since: chrono::DateTime<Utc>,
) -> anyhow::Result<usize> {
    let mut total = 0usize;
    let mut after: Option<(String, String)> = None;
    loop {
        let (works, next) = library
            .works_held_since(since, after.as_ref(), PASS_PAGE)
            .await?;
        total += works.len();
        library
            .want_store_entities_for_works(&works, Utc::now())
            .await?;
        match next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    Ok(total)
}

/// Queues a fill for each local listing storefront that has due ids.
///
/// # Errors
///
/// Returns the library or admission error.
async fn queue_due(state: &AppState, library: &LibraryStore) -> anyhow::Result<()> {
    for (source, kinds) in listing_sources(state).await {
        let due = library
            .due_store_entities(source.plugin_key(), &kinds, Utc::now() - FILL_STALE, 1)
            .await?;
        if due.is_empty() {
            continue;
        }
        if let Some(instance) = source.plugin_instance_id() {
            enqueue_catalog_fill(
                state,
                source.plugin_key(),
                instance,
                JobTrigger::Scheduler,
                Duration::ZERO,
            )
            .await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use bookclerk_library::{DomainEventRecord, JobKind, JobPayload, JobTrigger};
    use bookclerk_resolve as resolve;
    use bookclerk_source::{CatalogHit, EntityKind, EntityPage, EntityQuery};

    use super::{
        can_start_target, event_works, run_catalog_fill, want_followed, want_page_entities,
        want_works,
    };

    /// A series id [`SeriesStore`] fails to list.
    const UNLISTED: &str = "UNLISTED";

    /// A storefront that lists one series of two books.
    struct SeriesStore;

    #[async_trait::async_trait]
    impl bookclerk_source::ContentSource for SeriesStore {
        fn id(&self) -> &str {
            "audible"
        }

        fn plugin_instance_id(&self) -> Option<&str> {
            Some("inst-audible")
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::Oauth
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "audible",
                name: "Audible",
                bg: "#000000",
                fg: "#ffffff",
                accent: "#111111",
                icon_url: "https://example.invalid/icon",
            }
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            Err(bookclerk_source::SourceError::api("not in this test"))
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            Err(bookclerk_source::SourceError::api("not in this test"))
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            _opts: &bookclerk_source::FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            Err(bookclerk_source::SourceError::api("not in this test"))
        }

        fn answers_entity_listing(&self, kind: EntityKind) -> bool {
            kind == EntityKind::Series
        }

        async fn list_entity(
            &self,
            query: &EntityQuery,
        ) -> bookclerk_source::Result<Option<EntityPage>> {
            if query.store_id == UNLISTED {
                return Err(bookclerk_source::SourceError::api("the listing failed"));
            }
            let book = |n: u32| CatalogHit {
                product_id: format!("B00000000{n}"),
                title: format!("Book {n}"),
                work_kind: bookclerk_source::records::WorkKind::Book,
                expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                media_kind: bookclerk_source::records::MediaKind::Audio,
                ..CatalogHit::default()
            };
            Ok(Some(EntityPage {
                found: true,
                profile: bookclerk_plugin_abi::EntityProfile {
                    name: Some("The Expanse".into()),
                    ..Default::default()
                },
                hits: vec![book(1), book(2)],
                next_page: None,
                total: Some(2),
            }))
        }
    }

    #[tokio::test]
    async fn a_held_books_series_is_listed_once_by_its_stores_fill() {
        let files = tempfile::tempdir().unwrap();
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        state
            .sources
            .write()
            .await
            .register(std::sync::Arc::new(SeriesStore));
        let draft = resolve::ListingDraft {
            plugin_key: "audible".into(),
            marketplace: Some("us".into()),
            product_id: "B000000001".into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            title: "Book 1".into(),
            series: vec![("The Expanse".into(), Some("1".into()))],
            store_ids: vec![resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Series),
                name: "The Expanse".into(),
                value: "SERIES1".into(),
            }],
            ..resolve::ListingDraft::default()
        };
        let listing = resolve::Listing::from_draft(&draft).unwrap();
        let recorded = library
            .record_catalog_listings(&[bookclerk_library::CatalogListing {
                draft,
                detail: bookclerk_library::ListingDetail::default(),
                offers: Vec::new(),
            }])
            .await
            .unwrap();
        let works = library
            .works_of_listings(&[recorded.ids[0].clone().unwrap()])
            .await
            .unwrap();
        assert_eq!(works.len(), 1, "{listing:?}");

        let queued = want_works(
            &state,
            &library,
            &works,
            JobTrigger::Scheduler,
            std::time::Duration::ZERO,
        )
        .await
        .unwrap();
        assert_eq!(queued, 1);
        let fills: Vec<_> = library
            .list_jobs(100)
            .await
            .unwrap()
            .into_iter()
            .filter(|job| job.kind == JobKind::CatalogFill)
            .collect();
        assert_eq!(fills.len(), 1);
        let payload = JobPayload {
            plugin_instance_id: Some("inst-audible".into()),
            ..JobPayload::default()
        };
        let summary = run_catalog_fill(&state, &payload, None).await.unwrap();
        assert!(summary.contains("listed 1 series"), "{summary}");
        assert!(summary.contains("pooled 2 book(s)"), "{summary}");
        let day = chrono::Utc::now().format("%Y-%m-%d").to_string();
        assert_eq!(
            library
                .catalog_fill_calls_on("audible", &day)
                .await
                .unwrap(),
            1
        );
        // Listed now, so not again until it is stale.
        let again = run_catalog_fill(&state, &payload, None).await.unwrap();
        assert!(again.contains("listed 0 series"), "{again}");
        // An instance this node does not serve lists nothing.
        let elsewhere = JobPayload {
            plugin_instance_id: Some("inst-other".into()),
            ..JobPayload::default()
        };
        let none = run_catalog_fill(&state, &elsewhere, None).await.unwrap();
        assert!(none.contains("lists nothing on this node"), "{none}");
    }

    /// A fill nobody waits for is claimed after the other jobs, and gives
    /// the worker up after one id while another job waits. Claimed again it
    /// goes on with the next id and counts both.
    #[tokio::test]
    async fn a_fill_gives_way_to_a_waiting_job() {
        let files = tempfile::tempdir().unwrap();
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        state
            .sources
            .write()
            .await
            .register(std::sync::Arc::new(SeriesStore));
        let keys: Vec<_> = ["SERIES1", "SERIES2"]
            .into_iter()
            .map(|value| bookclerk_library::StoreEntityKey {
                kind: bookclerk_library::StoreEntityKindKey::Series,
                scheme: "audible".into(),
                marketplace: "us".into(),
                value: value.into(),
            })
            .collect();
        let now = chrono::Utc::now();
        library
            .refresh_store_entities(&keys, now, now)
            .await
            .unwrap();
        super::enqueue_catalog_fill(
            &state,
            "audible",
            "inst-audible",
            JobTrigger::Scheduler,
            std::time::Duration::ZERO,
        )
        .await
        .unwrap();
        let claim = || async {
            library
                .claim_next_job(super::JobResourceClass::Network, "worker", 60)
                .await
                .unwrap()
        };
        let ctx_of = |job: &bookclerk_library::JobRecord| super::JobExecCtx {
            fence: job.fence().unwrap(),
            cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            attempt_count: job.attempt_count,
            dedup_key: job.dedup_key.clone(),
            lease_expires_at: job.lease_expires_at,
            checkpoint: job.payload.checkpoint.clone(),
            invocation_sequence: 1,
            host: None,
            host_bindings: None,
        };
        // The routed claim resolves requirements; this one takes the job as
        // a node without them would.
        clear_requirements(&library).await;
        let fill = claim().await.expect("the fill");
        assert_eq!(fill.kind, JobKind::CatalogFill);
        // Queued while the fill runs, and claimed before it.
        library
            .enqueue_job(bookclerk_library::EnqueueJobSpec {
                kind: JobKind::DiscoverFeed,
                payload: JobPayload {
                    subject: Some("operator".into()),
                    ..JobPayload::default()
                },
                priority: 0,
                max_attempts: 3,
                max_pending: 100,
                run_after: None,
            })
            .await
            .unwrap();
        let parked = run_catalog_fill(&state, &fill.payload, Some(&ctx_of(&fill)))
            .await
            .unwrap();
        assert!(parked.contains("listed 1 so far"), "{parked}");
        assert_eq!(claim().await.expect("ranking").kind, JobKind::DiscoverFeed);

        tokio::time::sleep(super::FILL_PAUSE).await;
        let again = claim().await.expect("the fill again");
        assert_eq!(again.id, fill.id);
        let done = run_catalog_fill(&state, &again.payload, Some(&ctx_of(&again)))
            .await
            .unwrap();
        assert!(done.contains("listed 2 series"), "{done}");
    }

    /// A page someone opened raises the fill it folds into, which then
    /// keeps its worker; an id the store fails to list goes to the back and is
    /// tried once a run, also when the run was parked in between.
    #[tokio::test]
    async fn a_page_raises_a_waiting_fill_and_an_unlisted_id_is_tried_once() {
        let files = tempfile::tempdir().unwrap();
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        state
            .sources
            .write()
            .await
            .register(std::sync::Arc::new(SeriesStore));
        let key = |value: &str| bookclerk_library::StoreEntityKey {
            kind: bookclerk_library::StoreEntityKindKey::Series,
            scheme: "audible".into(),
            marketplace: "us".into(),
            value: value.into(),
        };
        let now = chrono::Utc::now();
        for (value, minutes) in [(UNLISTED, 2), ("SERIES1", 1)] {
            let wanted = now - chrono::Duration::minutes(minutes);
            library
                .refresh_store_entities(&[key(value)], wanted, wanted)
                .await
                .unwrap();
        }
        let queue = |trigger| {
            super::enqueue_catalog_fill(
                &state,
                "audible",
                "inst-audible",
                trigger,
                std::time::Duration::ZERO,
            )
        };
        let super::AdmitJob::Created(id) = queue(JobTrigger::Scheduler).await.unwrap() else {
            panic!("no fill was queued");
        };
        let other = bookclerk_library::EnqueueJobSpec {
            kind: JobKind::DiscoverFeed,
            payload: JobPayload {
                subject: Some("operator".into()),
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts: 3,
            max_pending: 100,
            run_after: None,
        };
        library.enqueue_job(other).await.unwrap();
        let network = super::JobResourceClass::Network;
        assert!(library.job_waits_above(network, &id).await.unwrap());

        // A parked run remembers the ids that failed.
        let turn = super::FillTurn {
            passed: vec![key(UNLISTED)],
            ..super::FillTurn::default()
        };
        let json = serde_json::to_string(&turn).unwrap();
        assert_eq!(
            serde_json::from_str::<super::FillTurn>(&json).unwrap(),
            turn
        );

        queue(JobTrigger::Api).await.unwrap();
        assert!(!library.job_waits_above(network, &id).await.unwrap());
        assert_eq!(library.get_job(&id).await.unwrap().unwrap().priority, 0);

        let payload = library.get_job(&id).await.unwrap().unwrap().payload;
        let done = run_catalog_fill(&state, &payload, None).await.unwrap();
        assert!(done.contains("listed 1 series"), "{done}");
        let due = library
            .due_store_entities(
                "audible",
                &[super::StoreEntityKindKey::Series],
                now - super::FILL_STALE,
                10,
            )
            .await
            .unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].key, key(UNLISTED));
        let day = chrono::Utc::now().format("%Y-%m-%d").to_string();
        assert_eq!(
            library
                .catalog_fill_calls_on("audible", &day)
                .await
                .unwrap(),
            2
        );
    }

    /// Drops what the waiting jobs require of their node, which only the
    /// routed claim checks.
    async fn clear_requirements(library: &bookclerk_library::LibraryStore) {
        for job in library.list_jobs(100).await.unwrap() {
            let payload = JobPayload {
                requires: Vec::new(),
                node_id: None,
                ..job.payload.clone()
            };
            library
                .rewrite_pending_job_payload(&job.id, job.lease_generation, &payload)
                .await
                .unwrap();
        }
    }

    #[test]
    fn a_target_starts_only_with_calls_enough_to_list_it() {
        let pages = u64::from(bookclerk_discover::MAX_FILL_PAGES);
        assert!(can_start_target(500, 0));
        assert!(can_start_target(500, 500 - pages));
        assert!(!can_start_target(500, 500 - pages + 1));
        assert!(!can_start_target(500, 500));
        assert!(!can_start_target(500, 900));
        // A cap below a whole listing still starts with the whole cap.
        assert!(can_start_target(2, 0));
        assert!(!can_start_target(2, 1));
    }

    #[tokio::test]
    async fn a_page_queues_no_fill_once_the_stores_calls_are_spent() {
        let files = tempfile::tempdir().unwrap();
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        state
            .sources
            .write()
            .await
            .register(std::sync::Arc::new(SeriesStore));
        let key = bookclerk_library::StoreEntityKey {
            kind: bookclerk_library::StoreEntityKindKey::Series,
            scheme: "audible".into(),
            marketplace: "us".into(),
            value: "SERIES1".into(),
        };
        // Never listed: the page queues a fill and says it is filling.
        assert!(want_page_entities(&state, &library, std::slice::from_ref(&key)).await);
        // With the day's calls spent, a fill would list nothing and its end
        // would re-read the page; the page waits for tomorrow instead.
        let cap = state.config.read().await.discovery.catalog_fill_daily_calls;
        let day = chrono::Utc::now().format("%Y-%m-%d").to_string();
        library
            .add_catalog_fill_calls("audible", &day, u64::from(cap))
            .await
            .unwrap();
        assert!(!want_page_entities(&state, &library, std::slice::from_ref(&key)).await);
        // A stale profile of a store with no calls left stays readable: the
        // page keeps its text until a fill can replace it.
        let profile = bookclerk_library::StoreEntityProfile {
            found: true,
            name: Some("Dune".into()),
            ..Default::default()
        };
        library
            .record_store_entity_fill(
                &key,
                &profile,
                chrono::Utc::now() - chrono::Duration::days(8),
            )
            .await
            .unwrap();
        assert!(!want_page_entities(&state, &library, std::slice::from_ref(&key)).await);
        assert_eq!(
            library.store_entity_profile(&key).await.unwrap(),
            Some(profile)
        );
    }

    #[tokio::test]
    async fn a_series_many_people_follow_is_wanted_once() {
        let files = tempfile::tempdir().unwrap();
        let (_state, library) = crate::node_api::tests::test_state(&files).await;
        assert_eq!(want_followed(&library).await.unwrap(), 0, "no follows");
        let draft = resolve::ListingDraft {
            plugin_key: "audible".into(),
            marketplace: Some("us".into()),
            product_id: "B000000001".into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            title: "Book 1".into(),
            series: vec![("The Expanse".into(), Some("1".into()))],
            store_ids: vec![resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Series),
                name: "The Expanse".into(),
                value: "SERIES1".into(),
            }],
            ..resolve::ListingDraft::default()
        };
        let recorded = library
            .record_catalog_listings(&[bookclerk_library::CatalogListing {
                draft,
                detail: bookclerk_library::ListingDetail::default(),
                offers: Vec::new(),
            }])
            .await
            .unwrap();
        let works = library
            .works_of_listings(&[recorded.ids[0].clone().unwrap()])
            .await
            .unwrap();
        let series = library
            .series_of_works(&works, None)
            .await
            .unwrap()
            .remove(0)
            .entity
            .id;
        for subject in [
            bookclerk_library::DiscoverSubject::User(1),
            bookclerk_library::DiscoverSubject::User(2),
        ] {
            library
                .set_follow(
                    &subject,
                    None,
                    &bookclerk_library::FollowChoice {
                        kind: bookclerk_library::FollowKind::Series,
                        id: &series,
                        notify: Some(true),
                        wish_track: None,
                    },
                    bookclerk_library::ChangeOrigin::Patron,
                )
                .await
                .unwrap()
                .expect("the series exists");
        }
        // Both follows are looked at; the series' store id is wanted once.
        assert_eq!(want_followed(&library).await.unwrap(), 2);
    }

    #[tokio::test]
    async fn only_a_new_holding_or_an_open_wish_names_works() {
        let files = tempfile::tempdir().unwrap();
        let (_state, library) = crate::node_api::tests::test_state(&files).await;
        let event = |event_type: &str, payload: &str| -> DomainEventRecord {
            serde_json::from_value(serde_json::json!({
                "id": "e",
                "event_type": event_type,
                "schema_version": 1,
                "occurred_at": chrono::Utc::now(),
                "account_id": "",
                "correlation_id": "",
                "causation_id": "",
                "dedup_key": "",
                "payload": payload,
                "ordering_key": "",
                "dispatch_state": "pending",
                "created_at": chrono::Utc::now(),
            }))
            .expect("record")
        };
        let cancelled = event(
            "wishlist_removed",
            r#"{"requestId":"r1","identityId":null}"#,
        );
        assert!(event_works(&library, &cancelled, Vec::new())
            .await
            .unwrap()
            .is_empty());
        let unknown_wish = event("wishlist_added", r#"{"requestId":"r1","identityId":null}"#);
        assert!(event_works(&library, &unknown_wish, Vec::new())
            .await
            .unwrap()
            .is_empty());
        let unknown_listing = event("holding_added", r#"{"listingId":"nope","holder":"x"}"#);
        assert!(event_works(&library, &unknown_listing, Vec::new())
            .await
            .unwrap()
            .is_empty());
        assert!(
            event_works(&library, &event("holding_added", "{}"), Vec::new())
                .await
                .is_err()
        );
        assert!(
            event_works(&library, &event("book_acquired", "{}"), Vec::new())
                .await
                .unwrap()
                .is_empty()
        );
    }
}
