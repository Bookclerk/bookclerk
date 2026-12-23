//! Store sync's host consumer of a patron's reading and wishlist events, and the job
//! it queues (`docs/adr/store-personal-state.md`).
//!
//! When a patron finishes a book, rates it, reviews it, moves it to
//! another shelf or stops listening, or wishes for a book, the library
//! publishes an event for it (`docs/plugins/abi.md`, *Reading events* and
//! *Wishlist and follow events*). The daemon registers one
//! library-wide consumer, [`STORE_SYNC_CONSUMER_ID`], for the changes the
//! patron made themselves, and each delivery queues one `personal_sync`
//! job per store account that may hold the work. A change a sync read from
//! a store, an import or a linked library is not sent on from here: the
//! next scan of the account merges it.
//!
//! Wishes have one more source, Bookclerk itself: a wish made from a
//! follow goes to the patron's want-to-read list too, and a wish the store
//! lookups place on another work is synced again under that work.
//!
//! The job requires the account's storefront instance, so it runs on a
//! node that has it, and it survives a restart.

use std::sync::Arc;
use std::time::Duration;

use bookclerk_control_plane::{default_instance_for_key, deployed_on_database_node};
use bookclerk_library::{
    DomainEventRecord, EnqueueJobSpec, EventCatalogSubscription, EventDeliveryRecord, JobKind,
    JobPayload, JobTrigger, LibraryStore, PROGRESS_FINISHED, PROGRESS_UPDATED, RATING_REMOVED,
    RATING_SAVED, READING_STATUS_CHANGED, REVIEW_REMOVED, REVIEW_SAVED, WISHLIST_ADDED,
    WISHLIST_REMOVED, WISHLIST_UPDATED,
};
use bookclerk_source::{AccountMatch, SourceError};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use tracing::{debug, warn};

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::{
    admit, queue_limits, starts_too_soon, JobFailedForGood, JOB_SUSPENDED_DETAIL_PREFIX,
};
use crate::personal_sync::{CLOSE_DELAY, EDIT_DELAY};

/// Catalog id of the store sync's consumer. The `host:` scheme is neither
/// a plugin key provenance nor a node consumer (`node:`), so it never
/// collides with a plugin's deliveries.
pub const STORE_SYNC_CONSUMER_ID: &str = "host:store-sync";

/// The event types a store may hear of.
pub const STORE_SYNC_EVENT_TYPES: [&str; 10] = [
    PROGRESS_UPDATED,
    PROGRESS_FINISHED,
    READING_STATUS_CHANGED,
    RATING_SAVED,
    RATING_REMOVED,
    REVIEW_SAVED,
    REVIEW_REMOVED,
    WISHLIST_ADDED,
    WISHLIST_UPDATED,
    WISHLIST_REMOVED,
];

/// The wishlist events among them, whose origin [`Change::goes_to_stores`]
/// reads: a filter matches one value, and two origins may sync.
const WISHLIST_EVENT_TYPES: [&str; 3] = [WISHLIST_ADDED, WISHLIST_UPDATED, WISHLIST_REMOVED];

/// How long a delivery waits when the sync it needs has already started
/// and may have read the state before the change.
const RUNNING_RETRY: Duration = Duration::from_secs(30);

/// Redeliveries before a delivery is dead-lettered: ten minutes of
/// [`RUNNING_RETRY`] waits outlast a slow store.
const MAX_RETRIES: u32 = 20;

/// Attempts a sync gets before the change is left to the next scan. The
/// queue's backoff spreads them over about three minutes.
const SYNC_ATTEMPTS: i64 = 6;

/// How long a sync parks when a branch keeps the account's sign-in and was
/// asked to refresh it, one wait per try. The branch looks for such
/// requests every minute while it is connected.
const KEEPER_WAITS: [Duration; 3] = [
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(20 * 60),
];

/// How long a sync parks when the store asked to be left alone without
/// saying for how long.
const RATE_LIMIT_WAIT: Duration = Duration::from_secs(15 * 60);

/// A sync older than this stops waiting for a store that asks to be left
/// alone; the next scan of the account carries the change.
const RATE_LIMIT_GIVE_UP: Duration = Duration::from_secs(6 * 60 * 60);

/// True when `plugin_id` is the store sync's consumer.
#[must_use]
pub fn is_store_sync_consumer_id(plugin_id: &str) -> bool {
    plugin_id == STORE_SYNC_CONSUMER_ID
}

/// The consumer's catalog subscriptions: schema 1 of each event, the
/// reading events only for the changes a patron made themselves.
#[must_use]
pub fn catalog_subscriptions() -> Vec<EventCatalogSubscription> {
    STORE_SYNC_EVENT_TYPES
        .iter()
        .map(|event_type| {
            let mut sub = EventCatalogSubscription::new(*event_type, vec![1]);
            if !WISHLIST_EVENT_TYPES.contains(event_type) {
                sub.filter = Some(serde_json::json!({
                    "origin": bookclerk_library::ChangeOrigin::Patron.as_str(),
                }));
            }
            sub.max_retries = Some(MAX_RETRIES);
            sub
        })
        .collect()
}

/// Heartbeats this node's row for the store sync's consumer.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `node_id` - This node's catalog id.
pub async fn upsert_catalog_row(library: &LibraryStore, node_id: &str) {
    if let Err(err) = library
        .upsert_event_subscriber(
            node_id,
            STORE_SYNC_CONSUMER_ID,
            &catalog_subscriptions(),
            true,
        )
        .await
    {
        warn!(error = %err, "store sync consumer catalog upsert failed");
    }
}

/// Who made a change, as an event's `origin` spells
/// [`bookclerk_library::ChangeOrigin`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Origin {
    /// The patron.
    Patron,
    /// A store sync.
    Store,
    /// A linked library.
    Library,
    /// An import or the command line.
    Import,
    /// Bookclerk itself.
    Host,
}

/// The part of a reading or wishlist event's payload the consumer reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Change {
    /// The patron; a wish that belongs to no user syncs nothing.
    user_id: Option<i64>,
    /// The work; an edition the library has no work for syncs nothing.
    work_id: Option<String>,
    /// Who made the change.
    origin: Origin,
    /// The work a moved wish was for before; `None` on every other event.
    previous_work_id: Option<String>,
}

impl Change {
    /// Whether the patron's stores hear of this change from here.
    ///
    /// Of Bookclerk's own changes only a new wish and one that now stands
    /// for another work do: finished store lookups change nothing on a
    /// want-to-read list, and the removal of a folded wish is no wish the
    /// patron took back.
    fn goes_to_stores(&self, event_type: &str) -> bool {
        match self.origin {
            Origin::Patron => true,
            Origin::Host => event_type == WISHLIST_ADDED || self.previous_work_id.is_some(),
            Origin::Store | Origin::Library | Origin::Import => false,
        }
    }
}

/// How long the sync an event queues waits: a patron who stopped listening
/// may open the store's own app next, while edits come in bursts.
fn delay_of(event_type: &str) -> Duration {
    if [PROGRESS_UPDATED, PROGRESS_FINISHED].contains(&event_type) {
        CLOSE_DELAY
    } else {
        EDIT_DELAY
    }
}

/// Queues a sync of `work_id` on each store account the patron's change
/// may go to.
///
/// # Arguments
///
/// * `state` - Daemon state (for job admission and its storefronts).
/// * `library` - Open library store.
/// * `change` - The patron and the work.
/// * `delay` - How long each job waits.
/// * `since` - When the event was published: an account whose sync was
///   queued after it needs no other.
///
/// # Returns
///
/// False when a sync that needs to run had already started, or the queue
/// is full, so the delivery has to come back.
///
/// # Errors
///
/// Returns a library or admission error.
async fn queue_syncs(
    state: &AppState,
    library: &LibraryStore,
    change: &Change,
    delay: Duration,
    since: DateTime<Utc>,
) -> anyhow::Result<bool> {
    let (Some(user_id), Some(work_id)) = (change.user_id, change.work_id.as_deref()) else {
        return Ok(true);
    };
    let (max_pending, max_attempts) = queue_limits(state).await;
    let run_after = chrono::Duration::from_std(delay)
        .ok()
        .map(|delay| Utc::now() + delay);
    let mut all_queued = true;
    for (plugin_key, account_id) in library.personal_sync_accounts_for(user_id, work_id).await? {
        // A storefront that runs here says whether it keeps any of this;
        // the node that runs another one finds out in the job.
        let here = state.sources.read().await.get(&plugin_key);
        if here.is_some_and(|source| !source.personal_state_support().any()) {
            continue;
        }
        let Some(instance) = default_instance_for_key(library, &plugin_key).await? else {
            debug!(plugin_key, "the account's storefront is not installed");
            continue;
        };
        // A branch with its own database never claims a sync. The scan that
        // follows the storefront's next deployment merges the change.
        if !deployed_on_database_node(library, instance.id.as_str()).await? {
            debug!(plugin_key, "no node that can sync runs the storefront");
            continue;
        }
        let payload = JobPayload {
            account: Some(account_id),
            account_match: AccountMatch::ExactId,
            title: Some(work_id.to_owned()),
            plugin_instance_id: Some(instance.id.as_str().to_owned()),
            plugin_id: Some(plugin_key),
            trigger: JobTrigger::Scheduler,
            ..JobPayload::default()
        };
        if library
            .job_admitted_since(&JobKind::PersonalSync.dedup_key(&payload), since)
            .await?
        {
            continue;
        }
        let admitted = admit(
            state,
            EnqueueJobSpec {
                kind: JobKind::PersonalSync,
                payload,
                priority: 0,
                max_attempts: max_attempts.max(SYNC_ATTEMPTS),
                max_pending,
                run_after,
            },
        )
        .await?;
        all_queued &= !starts_too_soon(library, &admitted).await?;
    }
    Ok(all_queued)
}

/// Handles one claimed delivery for the store sync's consumer: queue the
/// syncs, then ack; retry later when a needed sync had already started;
/// dead-letter a body this consumer cannot read.
///
/// # Arguments
///
/// * `state` - Daemon state.
/// * `library` - Open library store.
/// * `event` - The delivered event.
/// * `delivery` - The claimed delivery.
pub async fn run_store_sync_delivery(
    state: &AppState,
    library: &LibraryStore,
    event: &DomainEventRecord,
    delivery: &EventDeliveryRecord,
) {
    let fence = delivery.fence();
    let change = match serde_json::from_str::<Change>(&event.payload) {
        Ok(change) => change,
        Err(err) => {
            let reason = format!("bad {} payload: {err}", event.event_type);
            warn!(event_id = %event.id, %reason, "store sync refused an event");
            let _ = library.dead_letter_event_delivery(&fence, &reason).await;
            return;
        }
    };
    if !change.goes_to_stores(&event.event_type) {
        if let Err(err) = library.ack_event_delivery(&fence).await {
            warn!(delivery_id = %delivery.id, error = %err, "store sync delivery update failed");
        }
        return;
    }
    let delay = delay_of(&event.event_type);
    let result = match queue_syncs(state, library, &change, delay, event.created_at).await {
        Ok(true) => library.ack_event_delivery(&fence).await,
        Ok(false) => {
            library
                .retry_event_delivery(
                    &fence,
                    later(RUNNING_RETRY),
                    "a sync of this work already started",
                )
                .await
        }
        Err(err) => {
            warn!(event_id = %event.id, error = %err, "store sync could not be queued");
            library
                .fail_event_delivery(&fence, &format!("{err:#}"))
                .await
        }
    };
    if let Err(err) = result {
        warn!(delivery_id = %delivery.id, error = %err, "store sync delivery update failed");
    }
}

/// `wait` from now.
fn later(wait: Duration) -> DateTime<Utc> {
    chrono::Duration::from_std(wait)
        .ok()
        .and_then(|wait| Utc::now().checked_add_signed(wait))
        .unwrap_or_else(Utc::now)
}

/// How much longer a sync queued `age` ago waits before it asks the store
/// again; `None` when it stops waiting.
fn wait_after(err: &SourceError, age: Duration) -> Option<Duration> {
    match err {
        SourceError::SignInKeptElsewhere(_) => {
            let mut due = Duration::ZERO;
            KEEPER_WAITS.into_iter().find(|wait| {
                due += *wait;
                age < due
            })
        }
        SourceError::RateLimited(wait) => {
            let wait = wait.unwrap_or(RATE_LIMIT_WAIT).max(EDIT_DELAY);
            (age + wait < RATE_LIMIT_GIVE_UP).then_some(wait)
        }
        SourceError::NoAccounts(_)
        | SourceError::Auth(_)
        | SourceError::Api(_)
        | SourceError::Io(_)
        | SourceError::Library(_)
        | SourceError::Other(_) => None,
    }
}

/// Runs one `personal_sync` job: syncs the titles of one work on one store
/// account with the store.
///
/// A sync whose store asks for time, or whose sign-in a branch has to
/// refresh first, parks itself without spending an attempt.
///
/// # Arguments
///
/// * `state` - Daemon state.
/// * `payload` - The job's payload: the account, the work (`title`) and
///   the storefront instance.
/// * `ctx` - The job's claim.
///
/// # Returns
///
/// What the sync did, for the job row.
///
/// # Errors
///
/// Returns the store's or the database's error (retried with the queue's
/// backoff), and [`JobFailedForGood`] when the account's sign-in no longer
/// works.
pub async fn run_personal_sync(
    state: &Arc<AppState>,
    payload: &JobPayload,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let (Some(instance), Some(account), Some(work_id)) = (
        payload.plugin_instance_id.as_deref(),
        payload.account.as_deref(),
        payload.title.as_deref(),
    ) else {
        return Err(JobFailedForGood("the sync names no account or work".into()).into());
    };
    let source = state
        .sources
        .read()
        .await
        .all()
        .into_iter()
        .find(|source| source.plugin_instance_id() == Some(instance));
    let Some(source) = source else {
        anyhow::bail!("the account's storefront is not running on this node");
    };
    if !source.personal_state_support().any() {
        return Ok("the store keeps no reading state".into());
    }
    let library = state.library_snapshot().await;
    let scope = bookclerk_source::source_scope(&library, source.as_ref());
    let run = bookclerk_source::sync_personal_state(
        &library,
        source.as_ref(),
        &scope,
        account,
        Some(work_id),
    )
    .await;
    let err = match run {
        Ok(summary) if summary.failed > 0 => {
            anyhow::bail!("the store did not take {} title(s)", summary.failed)
        }
        Ok(summary) => {
            return Ok(match summary.skipped {
                Some(reason) => reason.to_owned(),
                None => format!(
                    "pulled={} pushed={} refused={} wished={} unwished={}",
                    summary.pulled,
                    summary.pushed,
                    summary.refused,
                    summary.wished,
                    summary.unwished
                ),
            })
        }
        Err(err) => err,
    };
    if let Some(ctx) = ctx {
        let queued = library.get_job(&ctx.fence.job_id).await?;
        let age = queued
            .and_then(|job| (Utc::now() - job.created_at).to_std().ok())
            .unwrap_or_default();
        if let Some(wait) = wait_after(&err, age) {
            let until = later(wait);
            let progress = err.to_string();
            if !library.defer_job(&ctx.fence, until, &progress).await? {
                anyhow::bail!("could not park the sync (lease fence lost)");
            }
            return Ok(format!("{JOB_SUSPENDED_DETAIL_PREFIX}{until} ({progress})"));
        }
    }
    match err {
        // Asking again changes nothing until someone signs in, or the
        // waits above ran out: the next scan carries the change.
        SourceError::Auth(message) | SourceError::SignInKeptElsewhere(message) => {
            Err(JobFailedForGood(message).into())
        }
        err @ SourceError::RateLimited(_) => Err(JobFailedForGood(err.to_string()).into()),
        err @ (SourceError::NoAccounts(_)
        | SourceError::Api(_)
        | SourceError::Io(_)
        | SourceError::Library(_)
        | SourceError::Other(_)) => Err(err.into()),
    }
}

#[cfg(test)]
#[path = "store_sync_tests.rs"]
mod tests;
