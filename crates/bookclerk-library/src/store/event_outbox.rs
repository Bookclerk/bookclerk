//! Durable domain-event outbox and per-subscriber deliveries.

#![allow(clippy::missing_docs_in_private_items)]

use crate::EntityKind;
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::anyhow;
use bookclerk_plugin_abi::DbValue;
use chrono::{Duration, Utc};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::{NotSet, Set},
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect, StreamTrait, TransactionTrait,
};
use uuid::Uuid;

use super::edition_files::TitleHolding;
use super::result_cap::is_result_too_large;
use super::{current_trace_parent, now_str, parse_dt, parse_dt_opt, LibraryStore};
use crate::column_read::SelectColumnExt;
use crate::entities::{
    domain_events, event_deliveries, event_outbox_stats, event_subscriber_nodes, plugin_instances,
};
use crate::error::{LibraryError, Result};
use crate::models::{
    catalog_subscribers_for_event, collapse_live_subscriber_nodes, event_may_wake,
    is_valid_queue_name, job_backoff_run_after, queue_name_or_bus, subscription_matches_event,
    AcquireStatus, DomainEventRecord, EventCatalogSubscription, EventDeliveryFence,
    EventDeliveryMetrics, EventDeliveryRecord, EventStreamPage, EventStreamRead, EventStreamStart,
    EventSubscriber, EventSubscriberCatalogRecord, EventSubscriberNodeRecord, PendingWakeProgress,
    PublishDomainEventOutcome, PublishDomainEventSpec, CORE_EVENTS_QUEUE,
    EVENT_DELIVERY_DEFAULT_RETENTION_SECS, EVENT_RESOURCE_CLASS_NETWORK,
    EVENT_SUBSCRIBER_HEARTBEAT_TTL_SECS, HOST_CONSUMER_PREFIX, QUEUE_CONTENT_TYPE_BYTES,
    QUEUE_CONTENT_TYPE_JSON, QUEUE_CONTENT_TYPE_TEXT,
};
use crate::store_support::{
    batch, bump_if_stamped, bump_on, exec_bumped_via, sea_probe, Bump, LiveTopic,
};

mod batches;
pub use batches::UndispatchedEvent;
use batches::{
    delivery_matches_catalog, wake_lease_free, FifoBarriers, NodeCatalog, WakeCandidate,
};

/// Whether `event` is a node message whose records were cleared (handled,
/// or an observability ask or answer past its ten minutes). Reconciliation
/// gives it no late first delivery: a handler would only read `{}`. One
/// that reconciliation read just before it was cleared still gets one,
/// which the consumer expires ([`LibraryStore::expire_event_delivery`]).
#[doc(hidden)]
pub fn cleared_node_message(event: &DomainEventRecord) -> bool {
    event.queue_name.starts_with("node.") && event.payload == "{}"
}

const STATE_PENDING: &str = "pending";
const STATE_DISPATCHED: &str = "dispatched";
const STATE_RUNNING: &str = "running";
const STATE_ACKED: &str = "acked";
const STATE_REJECTED: &str = "rejected";
const STATE_DEAD_LETTER: &str = "dead_letter";
/// A delivery that waited, due but never leased, past its consumer's
/// retention period. Terminal; pruned with acked and rejected rows.
const STATE_EXPIRED: &str = "expired";
/// Most deliveries one expiry pass examines, so a large backlog is worked
/// down over several maintenance runs instead of one long scan.
const EXPIRE_MAX_ROWS: usize = 10_000;
/// Binds an expiry `UPDATE` uses besides its id list.
const EXPIRE_FIXED_BINDS: u32 = 16;
const RECONCILE_PAGE: u64 = 200;
/// Pending-delivery claim page. Tests may override via [`set_claim_page_for_test`].
const EVENT_CLAIM_PAGE: u64 = 64;

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static CLAIM_PAGE_OVERRIDE: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
}

/// Override the claim candidate page size (library tests only).
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn set_claim_page_for_test(page: Option<u64>) {
    CLAIM_PAGE_OVERRIDE.with(|c| c.set(page));
}

fn claim_page_size() -> u64 {
    #[cfg(any(test, feature = "test-support"))]
    {
        if let Some(n) = CLAIM_PAGE_OVERRIDE.with(std::cell::Cell::get) {
            return n.max(1);
        }
    }
    EVENT_CLAIM_PAGE
}

/// Keyset after `(created_at, id)` so concurrent claims cannot skip rows via OFFSET.
fn claim_keyset_after(created_at: &str, id: &str) -> Condition {
    Condition::any()
        .add(event_deliveries::Column::CreatedAt.gt(created_at.to_string()))
        .add(
            Condition::all()
                .add(event_deliveries::Column::CreatedAt.eq(created_at.to_string()))
                .add(event_deliveries::Column::Id.gt(id.to_string())),
        )
}
/// Rows one [`LibraryStore::read_event_stream`] call may examine per event
/// it may return.
pub const EVENT_STREAM_SCAN_FACTOR: usize = 8;
/// Binds an event stream page query uses besides its type list: the queue,
/// the lower and upper time bounds, the account, the three keyset values and
/// the limit.
const EVENT_STREAM_FIXED_BINDS: u32 = 9;
/// Seconds an outbox row must age before [`LibraryStore::read_event_stream`]
/// returns it. `created_at` is stamped before the insert commits, so a
/// publication can commit after a newer one; a read that stops short of the
/// last few seconds never moves its cursor past a row that has yet to
/// appear. Newer events still reach subscribers through delivery.
pub const EVENT_STREAM_SETTLE_SECS: u64 = 30;
/// SET `run_after` / `updated_at` plus EXISTS `event_id` / `wake_lease_owner`.
const WAKE_UPDATE_FIXED_BINDS: usize = 4;
const EVENT_OUTBOX_STATS_ID: i64 = 1;
const EVENT_WAKE_FAR_FUTURE: &str = "9999-12-31T23:59:59+00:00";

/// Fenced sleeper UPDATE: one statement so a stale owner cannot clear a later registration.
fn wake_fenced_update_sql(id_count: usize) -> String {
    let placeholders = vec!["?"; id_count].join(", ");
    format!(
        "UPDATE event_deliveries SET \
            run_after = ?, resume_pending = 1, \
            wake_event_type = '', wake_filter_json = '', wake_grants_json = '', \
            updated_at = ? \
         WHERE id IN ({placeholders}) \
           AND state = 'pending' \
           AND EXISTS ( \
             SELECT 1 FROM domain_events \
             WHERE id = ? AND wake_pending = 1 AND wake_lease_owner = ? \
           )"
    )
}

fn wake_delivery_update_bind_count(id_count: usize) -> usize {
    WAKE_UPDATE_FIXED_BINDS + id_count
}

fn wake_in_chunk_size(max_binds: usize) -> usize {
    max_binds.saturating_sub(WAKE_UPDATE_FIXED_BINDS).max(1)
}

/// Execute leftover canonical host SQL (`?` placeholders).
async fn exec_host_sql<C>(
    db: &C,
    in_process: bool,
    sql: &str,
    values: impl IntoIterator<Item = sea_orm::Value>,
) -> Result<u64>
where
    C: ConnectionTrait + StreamTrait,
{
    crate::sql_plan::execute_sql_on(
        in_process,
        db,
        sql,
        values,
        crate::migrations::host_sql_type_env(),
    )
    .await
}

/// Query leftover canonical host SQL (`?` placeholders).
async fn query_host_sql_first_text<C>(
    db: &C,
    in_process: bool,
    sql: &str,
    values: impl IntoIterator<Item = sea_orm::Value>,
    max_rows: u32,
) -> Result<Vec<String>>
where
    C: ConnectionTrait + StreamTrait,
{
    let values: Vec<sea_orm::Value> = values.into_iter().collect();
    if in_process {
        let rows = crate::sql_plan::query_sql_on(
            true,
            db,
            sql,
            values,
            crate::migrations::host_sql_type_env_ref(),
            max_rows,
        )
        .await?;
        return Ok(rows
            .into_iter()
            .filter_map(|row| match row.values.first() {
                Some(bookclerk_plugin_abi::DbValue::Text(s)) if !s.is_empty() => Some(s.clone()),
                _ => None,
            })
            .collect());
    }
    let rows = bookclerk_db_exec::query_canonical_stamped(
        db,
        sql,
        values,
        crate::migrations::host_sql_type_env_ref(),
    )
    .await
    .map_err(LibraryError::Orm)?;
    let mut ids = Vec::new();
    for row in rows {
        // The statement selects one column; a wider row is a bug in the SQL,
        // reported rather than read as an empty result.
        let id =
            crate::column_read::only_column::<Option<String>>(&row).map_err(LibraryError::Orm)?;
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Wake matching pending deliveries when `owner` still holds the event's wake lease.
///
/// With `store`, each chunk and its `deliveries` counter bump commit as one
/// host batch; without it (inside a local transaction) the bump follows on
/// `db`.
// The store joins the existing connection, fence and limit arguments; a
// struct for one internal caller pair would only rename them.
#[allow(clippy::too_many_arguments)]
#[doc(hidden)]
pub async fn wake_deliveries_fenced_on<C>(
    db: &C,
    store: Option<&LibraryStore>,
    in_process: bool,
    event_id: &str,
    owner: &str,
    ids: &[String],
    now: &str,
    max_binds: usize,
) -> Result<u32>
where
    C: ConnectionTrait + StreamTrait,
{
    if ids.is_empty() {
        return Ok(0);
    }
    let chunk_size = wake_in_chunk_size(max_binds);
    let mut woken = 0u32;
    for chunk in ids.chunks(chunk_size) {
        let sql = wake_fenced_update_sql(chunk.len());
        let mut values = Vec::with_capacity(wake_delivery_update_bind_count(chunk.len()));
        values.push(now.to_string().into());
        values.push(now.to_string().into());
        for id in chunk {
            values.push(id.clone().into());
        }
        values.push(event_id.to_string().into());
        values.push(owner.to_string().into());
        let affected = match store {
            // The wake and the counter bump commit as one batch, unless the
            // wake is too large for one batch statement.
            Some(store) => {
                let binds = values
                    .iter()
                    .map(bookclerk_db_exec::db_value_from_sea)
                    .collect::<std::result::Result<Vec<_>, String>>()
                    .map_err(|err| LibraryError::Other(anyhow!("wake bind: {err}")))?;
                let wake = crate::store_support::batch::exec(&sql, binds);
                if store.admits_statement(&wake) {
                    let reply = store
                        .execute_host_batch(crate::store_support::batch::request(
                            &format!("event-wake:{event_id}:{}", Uuid::new_v4()),
                            vec![wake, bump_if_stamped(LiveTopic::Deliveries, now)?],
                        ))
                        .await?;
                    crate::store_support::batch::rows_affected(&reply, 0)
                } else {
                    let affected = exec_host_sql(db, in_process, &sql, values).await?;
                    if affected > 0 {
                        store
                            .bump_after_oversized_write(LiveTopic::Deliveries)
                            .await;
                    }
                    affected
                }
            }
            // Inside the caller's local transaction.
            None => {
                let affected = exec_host_sql(db, in_process, &sql, values).await?;
                if affected > 0 {
                    bump_on(db, LiveTopic::Deliveries).await?;
                }
                affected
            }
        };
        woken = woken.saturating_add(u32::try_from(affected).unwrap_or(0));
    }
    Ok(woken)
}

thread_local! {
    static DISPATCH_EVENT_CALLS: AtomicU32 = const { AtomicU32::new(0) };
    static DISPATCH_PAGE_FAULTS: AtomicU32 = const { AtomicU32::new(0) };
    static DISPATCH_CHUNK_OVERRIDE: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(any(test, feature = "test-support"))]
static SNAPSHOT_CLAIM_BARRIER: std::sync::Mutex<Option<std::sync::Arc<tokio::sync::Barrier>>> =
    std::sync::Mutex::new(None);

/// Take and reset the dispatch-call counter (library tests only).
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn take_dispatch_event_calls() -> u32 {
    DISPATCH_EVENT_CALLS.with(|c| c.swap(0, Ordering::SeqCst))
}

/// Fail after the next `n` successful dispatch pages (tests only).
pub fn inject_dispatch_page_failures(n: u32) {
    DISPATCH_PAGE_FAULTS.with(|c| c.store(n, Ordering::SeqCst));
}

/// Override subscribers-per-plan for dispatch paging tests.
pub fn set_dispatch_chunk_for_test(chunk: Option<usize>) {
    DISPATCH_CHUNK_OVERRIDE.with(|c| c.set(chunk));
}

/// Serializes tests that install [`SNAPSHOT_CLAIM_BARRIER`].
///
/// The slot is process-global. A parallel test that swaps or clears it while
/// two participants are still on their way would leave one of them waiting on
/// a barrier the other never reaches, or let both skip the rendezvous.
#[cfg(any(test, feature = "test-support"))]
static SNAPSHOT_CLAIM_BARRIER_OWNER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Holds [`SNAPSHOT_CLAIM_BARRIER`] for one test until the guard drops.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub async fn own_snapshot_claim_barrier() -> tokio::sync::MutexGuard<'static, ()> {
    SNAPSHOT_CLAIM_BARRIER_OWNER.lock().await
}

/// Two-store tests wait here after observing an empty snapshot, before CAS.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn set_snapshot_claim_barrier(barrier: Option<std::sync::Arc<tokio::sync::Barrier>>) {
    *SNAPSHOT_CLAIM_BARRIER
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = barrier;
}

#[cfg(any(test, feature = "test-support"))]
tokio::task_local! {
    static SNAPSHOT_CLAIM_WAIT: ();
}

/// Runs `fut` as a snapshot-CAS participant.
///
/// The rendezvous barrier is process-global so two multi-thread tasks can meet,
/// but every dispatch calls [`wait_snapshot_claim_barrier`]. Only tasks inside
/// this scope wait; unrelated tests skip it so the suite cannot deadlock.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub async fn with_snapshot_claim_wait<F>(fut: F) -> F::Output
where
    F: std::future::Future,
{
    SNAPSHOT_CLAIM_WAIT.scope((), fut).await
}

#[cfg(any(test, feature = "test-support"))]
async fn wait_snapshot_claim_barrier() {
    if SNAPSHOT_CLAIM_WAIT.try_with(|_| ()).is_err() {
        return;
    }
    let barrier = SNAPSHOT_CLAIM_BARRIER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(b) = barrier {
        b.wait().await;
    }
}

#[cfg(not(any(test, feature = "test-support")))]
async fn wait_snapshot_claim_barrier() {}

fn parse_dispatch_snapshot(event_id: &str, json: &str) -> Result<Vec<EventSubscriber>> {
    /// One snapshot entry: a bare plugin id (legacy) or a subscriber object.
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Entry {
        /// Legacy snapshot: plugin ids only.
        Id(String),
        /// Current snapshot: the subscriber as dispatched.
        Subscriber(EventSubscriber),
    }
    let entries: Vec<Entry> = serde_json::from_str(json).map_err(|err| {
        LibraryError::Other(anyhow!(
            "domain event {event_id} has invalid dispatch_snapshot_json: {err}"
        ))
    })?;
    Ok(entries
        .into_iter()
        .map(|entry| match entry {
            Entry::Id(id) => EventSubscriber::plugin(id),
            Entry::Subscriber(sub) => sub,
        })
        .collect())
}

/// Current dispatch chunk override, if any.
pub(crate) fn dispatch_chunk_override() -> Option<usize> {
    DISPATCH_CHUNK_OVERRIDE.with(|c| c.get())
}

/// Operation id of one dispatch page.
///
/// A page that sends the event's frozen snapshot is `{operation_id}:p{page}`:
/// the snapshot makes a resumed page, or a retry of a first dispatch whose
/// reply was lost, send the same subscribers, so its receipt replays. Any
/// other list comes from a later caller and may differ between a retry and
/// the original call, so the page is named after its contents and whether it
/// marks the event dispatched (`{operation_id}:d{digest}`): a retry with the
/// same page replays, and a different page is a new operation instead of an
/// idempotency conflict.
///
/// # Arguments
///
/// * `operation_id` - The caller's operation id for the whole dispatch.
/// * `page` - Zero-based page index within the dispatch.
/// * `from_snapshot` - True when the dispatch sends the frozen snapshot.
/// * `subscribers` - The subscribers this page sends.
/// * `last` - True when this page marks the event dispatched.
///
/// # Errors
///
/// Returns [`LibraryError::Other`] when the page cannot be serialized.
fn dispatch_page_operation_id(
    operation_id: &str,
    page: usize,
    from_snapshot: bool,
    subscribers: &[EventSubscriber],
    last: bool,
) -> Result<String> {
    if from_snapshot {
        return Ok(format!("{operation_id}:p{page}"));
    }
    let json = serde_json::to_string(&(subscribers, last))
        .map_err(|e| LibraryError::Other(anyhow!("dispatch page: {e}")))?;
    let digest = crate::hash_token(&json);
    Ok(format!("{operation_id}:d{}", &digest[..16]))
}

fn take_dispatch_page_fault() -> bool {
    DISPATCH_PAGE_FAULTS.with(|c| {
        let n = c.load(Ordering::SeqCst);
        if n == 0 {
            false
        } else {
            c.store(n - 1, Ordering::SeqCst);
            true
        }
    })
}

/// Pauses between the tries to read back a delivery just claimed.
const CLAIM_READ_BACK_PAUSES: [std::time::Duration; 2] = [
    std::time::Duration::from_millis(50),
    std::time::Duration::from_millis(250),
];

impl LibraryStore {
    /// Persist a domain event. Duplicate `(account_id, source, event_type, dedup_key)`
    /// coalesces. Wake processing is left to [`Self::process_pending_wakes`].
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails, or
    /// [`LibraryError::Other`] when the payload exceeds 64 KiB.
    pub async fn publish_domain_event(
        &self,
        spec: PublishDomainEventSpec,
    ) -> Result<PublishDomainEventOutcome> {
        let spec = prepare_publish_domain_event(spec)?;
        if let Some(atomic) = &self.atomic {
            return atomic.publish_domain_event(spec).await;
        }
        // In-process fallback for a store opened without an atomic backend
        // (local tools and tests). Hosts attach the database plugin's named
        // atomic operation above; an external adapter refuses this `begin()`.
        #[allow(clippy::disallowed_methods)]
        let txn = self.db.begin().await.map_err(LibraryError::Orm)?;
        match publish_domain_event_on(&txn, spec).await {
            Ok(outcome) => {
                txn.commit().await.map_err(LibraryError::Orm)?;
                Ok(outcome)
            }
            Err(err) => {
                let _ = txn.rollback().await;
                Err(err)
            }
        }
    }

    /// Snapshot matching subscribers and create one delivery row per plugin.
    ///
    /// Idempotent under replay: existing `(event_id, plugin_id)` rows are kept.
    /// Marks the outbox row `dispatched` in the same transaction.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    pub async fn dispatch_event_deliveries(
        &self,
        event_id: &str,
        subscribers: &[EventSubscriber],
        operation_id: &str,
    ) -> Result<u32> {
        DISPATCH_EVENT_CALLS.with(|c| {
            c.fetch_add(1, Ordering::SeqCst);
        });
        if let Some(atomic) = &self.atomic {
            let row = domain_events::Entity::find_by_id(event_id)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
                .ok_or_else(|| LibraryError::not_found(EntityKind::DomainEvent, event_id))?;
            // The subscriber snapshot is frozen for the pages of the first
            // dispatch only, so a page that resumes after a crash sees the
            // same list. Once the event is dispatched, a call adds deliveries
            // for subscribers that joined since (catalog reconciliation), so
            // it takes the subscribers it was given; `INSERT OR IGNORE`
            // keeps the rows that exist.
            let (snapshot, from_snapshot) = if row.dispatch_state == STATE_PENDING {
                let snapshot = self
                    .load_or_init_dispatch_snapshot(row, subscribers)
                    .await?;
                (snapshot, true)
            } else {
                // A retry of the first dispatch (its reply lost after the
                // final page) sends the frozen list again and replays its
                // receipts; any other list is a later reconciliation.
                let frozen = row.dispatch_snapshot_json.trim();
                let same =
                    !frozen.is_empty() && parse_dispatch_snapshot(event_id, frozen)? == subscribers;
                (subscribers.to_vec(), same)
            };
            let chunk = self.dispatch_chunk_size().max(1);
            if snapshot.is_empty() {
                return atomic
                    .dispatch_event_deliveries(event_id, &[], operation_id, true)
                    .await;
            }
            let mut total = 0u32;
            let mut start = 0usize;
            let mut page = 0usize;
            while start < snapshot.len() {
                let end = (start + chunk).min(snapshot.len());
                let last = end == snapshot.len();
                let op = dispatch_page_operation_id(
                    operation_id,
                    page,
                    from_snapshot,
                    &snapshot[start..end],
                    last,
                )?;
                total += atomic
                    .dispatch_event_deliveries(event_id, &snapshot[start..end], &op, last)
                    .await?;
                if take_dispatch_page_fault() {
                    return Err(LibraryError::Other(anyhow!(
                        "injected dispatch page failure after page {page}"
                    )));
                }
                start = end;
                page += 1;
            }
            return Ok(total);
        }
        // In-process fallback for a store opened without an atomic backend
        // (local tools and tests). Hosts attach the database plugin's named
        // atomic operation above; an external adapter refuses this `begin()`.
        #[allow(clippy::disallowed_methods)]
        let txn = self.db.begin().await.map_err(LibraryError::Orm)?;
        match dispatch_event_deliveries_on(&txn, self.leftover_in_process(), event_id, subscribers)
            .await
        {
            Ok(n) => {
                txn.commit().await.map_err(LibraryError::Orm)?;
                Ok(n)
            }
            Err(err) => {
                let _ = txn.rollback().await;
                Err(err)
            }
        }
    }

    /// Returns the frozen dispatch subscriber snapshot of the pending event
    /// `row`, writing it on first use.
    async fn load_or_init_dispatch_snapshot(
        &self,
        row: domain_events::Model,
        subscribers: &[EventSubscriber],
    ) -> Result<Vec<EventSubscriber>> {
        let event_id = row.id.as_str();
        if !row.dispatch_snapshot_json.trim().is_empty() {
            return parse_dispatch_snapshot(event_id, &row.dispatch_snapshot_json);
        }
        let json = serde_json::to_string(subscribers).unwrap_or_else(|_| "[]".into());
        wait_snapshot_claim_barrier().await;
        let cas = domain_events::Entity::update_many()
            .col_expr(
                domain_events::Column::DispatchSnapshotJson,
                sea_orm::sea_query::Expr::value(json.clone()),
            )
            .filter(domain_events::Column::Id.eq(event_id))
            .filter(domain_events::Column::DispatchSnapshotJson.eq(""))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if cas.rows_affected == 0 {
            let row = domain_events::Entity::find_by_id(event_id)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
                .ok_or_else(|| LibraryError::not_found(EntityKind::DomainEvent, event_id))?;
            return parse_dispatch_snapshot(event_id, &row.dispatch_snapshot_json);
        }
        Ok(subscribers.to_vec())
    }

    /// Next undispatched outbox row (oldest first).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn next_undispatched_event(&self) -> Result<Option<DomainEventRecord>> {
        let row = domain_events::Entity::find()
            .filter(domain_events::Column::DispatchState.eq(STATE_PENDING))
            .order_by_asc(domain_events::Column::CreatedAt)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        row.map(map_event).transpose()
    }

    /// Claim up to `limit` `wake_pending` events and process one delivery page each.
    ///
    /// Events of a type no suspended delivery waits for are finished together,
    /// without a claim of their own; they count as claimed.
    ///
    /// Each claimed event is leased with a unique UUID token so two processors
    /// cannot own the same slice (process `node_id` is not the fence — it is ABA
    /// across restarts). Cursor release and finish require that token.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read or wake write fails.
    pub async fn process_pending_wakes(
        &self,
        limit: u64,
        _owner: &str,
        lease_secs: u64,
    ) -> Result<PendingWakeProgress> {
        let page = limit.max(1).min(
            u64::try_from(crate::store_support::paging::result_page(self)).unwrap_or(u64::MAX),
        );
        let now = Utc::now();
        let now_s = now.to_rfc3339();
        let lease_expires =
            (now + Duration::seconds(i64::try_from(lease_secs).unwrap_or(60))).to_rfc3339();
        let (candidates, page) = shrink_on_large_result(page, |take| {
            let now_s = &now_s;
            async move {
                domain_events::Entity::find()
                    .select_only()
                    .column(domain_events::Column::Id)
                    .column(domain_events::Column::EventType)
                    .filter(domain_events::Column::WakePending.eq(1i64))
                    .filter(wake_lease_free(now_s))
                    .order_by_asc(domain_events::Column::CreatedAt)
                    .order_by_asc(domain_events::Column::Id)
                    .limit(take)
                    .into_model::<WakeCandidate>()
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::Orm)
            }
        })
        .await?;
        let mut still_pending = u64::try_from(candidates.len()).unwrap_or(0) >= page;
        let (candidates, finished) = self.finish_unawaited_wakes(candidates, &now_s).await?;
        let mut claimed = u32::try_from(finished).unwrap_or(u32::MAX);
        for row in candidates {
            let token = Uuid::new_v4().to_string();
            let cas = domain_events::Entity::update_many()
                .col_expr(
                    domain_events::Column::WakeLeaseOwner,
                    sea_orm::sea_query::Expr::value(Some(token.clone())),
                )
                .col_expr(
                    domain_events::Column::WakeLeaseExpiresAt,
                    sea_orm::sea_query::Expr::value(Some(lease_expires.clone())),
                )
                .filter(domain_events::Column::Id.eq(&row.id))
                .filter(domain_events::Column::WakePending.eq(1i64))
                .filter(wake_lease_free(&now_s))
                .exec(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            if cas.rows_affected != 1 {
                continue;
            }
            claimed = claimed.saturating_add(1);
            let Some(fresh) = domain_events::Entity::find_by_id(&row.id)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
            else {
                continue;
            };
            self.wake_one_claimed_page(&fresh, &token).await?;
            if let Some(after) = domain_events::Entity::find_by_id(&row.id)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
            {
                if after.wake_pending != 0 {
                    still_pending = true;
                }
            }
        }
        Ok(PendingWakeProgress {
            claimed,
            still_pending,
        })
    }

    async fn wake_one_claimed_page(&self, row: &domain_events::Model, owner: &str) -> Result<u32> {
        let page = self.wake_page();
        let max_binds = usize::try_from(self.max_binds).unwrap_or(usize::MAX);
        if self.atomic.is_some() {
            return wake_one_page_on(
                &self.db,
                Some(self),
                self.leftover_in_process(),
                row,
                owner,
                page,
                max_binds,
            )
            .await;
        }
        // In-process fallback for a store opened without an atomic backend
        // (local tools and tests). Hosts attach the database plugin's named
        // atomic operation above; an external adapter refuses this `begin()`.
        #[allow(clippy::disallowed_methods)]
        let txn = self.db.begin().await.map_err(LibraryError::Orm)?;
        match wake_one_page_on(
            &txn,
            None,
            self.leftover_in_process(),
            row,
            owner,
            page,
            max_binds,
        )
        .await
        {
            Ok(n) => {
                txn.commit().await.map_err(LibraryError::Orm)?;
                Ok(n)
            }
            Err(err) => {
                let _ = txn.rollback().await;
                Err(err)
            }
        }
    }

    /// Lease the next ready delivery with a fenced `pending` → `running` mutation.
    ///
    /// A delivery is one subscriber's own copy of an event, so a lease never
    /// takes work from another subscriber: it only picks which node runs this
    /// copy. Jobs, by contrast, are claimed (see `docs/internals/jobs.md`).
    ///
    /// When `node_id` is non-empty, this node’s own catalog must match the parent
    /// event’s type, schema version, and filter. The host loads the catalog and
    /// filters candidates in Rust, then CAS-updates one row (portable slot +
    /// `UPDATE … WHERE id = ? AND state = pending`). An empty `node_id` keeps
    /// plugin-id-only filtering (tests).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the claim write fails.
    #[allow(clippy::too_many_arguments)]
    pub async fn lease_next_event_delivery(
        &self,
        owner: &str,
        lease_secs: u64,
        operation_id: &str,
        plugin_ids: &[String],
        max_in_flight: u32,
        node_id: &str,
    ) -> Result<Option<EventDeliveryRecord>> {
        self.lease_next_event_delivery_due_by(
            owner,
            lease_secs,
            operation_id,
            plugin_ids,
            max_in_flight,
            node_id,
            Utc::now(),
        )
        .await
    }

    /// When the next waiting delivery comes due: the earliest `run_after`
    /// of a pending delivery that is not due yet (a retry's backoff, a
    /// suspended delivery's resume time).
    ///
    /// A delivery worker that found nothing to claim sleeps until then (or
    /// a commit signal, or its backstop) instead of polling. One index
    /// seek on `idx_event_deliveries_claim`.
    ///
    /// # Arguments
    ///
    /// * `plugin_ids` - The consumers the worker claims for (empty answers
    ///   `None`).
    /// * `after` - The cutoff of the claim that found nothing (`run_after`
    ///   at or before it was claimable). A delivery due after it is still
    ///   answered, even one that came due while the claim was in flight;
    ///   one due before it, which the claim passed over, is not.
    ///
    /// # Returns
    ///
    /// `None` when no pending delivery comes due after `after`.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn next_event_delivery_due(
        &self,
        plugin_ids: &[String],
        after: chrono::DateTime<Utc>,
    ) -> Result<Option<chrono::DateTime<Utc>>> {
        if plugin_ids.is_empty() {
            return Ok(None);
        }
        let now_s = after.to_rfc3339();
        let next: Option<String> = event_deliveries::Entity::find()
            .filter(event_deliveries::Column::State.eq(STATE_PENDING))
            .filter(event_deliveries::Column::PluginId.is_in(plugin_ids.to_vec()))
            .filter(event_deliveries::Column::RunAfter.gt(now_s))
            .order_by_asc(event_deliveries::Column::RunAfter)
            .limit(1)
            .into_column::<String, _>(event_deliveries::Column::RunAfter)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(next.as_deref().map(parse_dt))
    }

    /// When the earliest delivery lease still held after `after` runs out,
    /// unless its worker renews it.
    ///
    /// A delivery worker that found nothing to claim sleeps no longer than
    /// until then, so a crashed node's delivery is picked up as its lease
    /// ends. The read covers running deliveries only, of which there are at
    /// most as many as the library's nodes run at once, through the `state`
    /// prefix of `idx_event_deliveries_claim`.
    ///
    /// # Arguments
    ///
    /// * `after` - When the pass that found nothing started. A lease that ran
    ///   out before it was reclaimed by that pass, so it is not answered and
    ///   cannot spin the worker.
    ///
    /// # Returns
    ///
    /// `None` when no delivery is running under such a lease.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn next_event_delivery_lease_expiry(
        &self,
        after: chrono::DateTime<Utc>,
    ) -> Result<Option<chrono::DateTime<Utc>>> {
        let next: Option<String> = event_deliveries::Entity::find()
            .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
            .filter(event_deliveries::Column::LeaseExpiresAt.gt(after.to_rfc3339()))
            .order_by_asc(event_deliveries::Column::LeaseExpiresAt)
            .limit(1)
            .into_column::<String, _>(event_deliveries::Column::LeaseExpiresAt)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(next.as_deref().map(parse_dt))
    }

    /// [`Self::lease_next_event_delivery`] restricted to deliveries due at
    /// or before `due_by` (`run_after <= due_by`).
    ///
    /// A host that is not the best placed to run a plugin passes a cutoff in
    /// the past, so it only picks up deliveries the better hosts left
    /// waiting that long.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the claim write fails.
    #[allow(clippy::too_many_arguments)]
    pub async fn lease_next_event_delivery_due_by(
        &self,
        owner: &str,
        lease_secs: u64,
        operation_id: &str,
        plugin_ids: &[String],
        max_in_flight: u32,
        node_id: &str,
        due_by: chrono::DateTime<Utc>,
    ) -> Result<Option<EventDeliveryRecord>> {
        if plugin_ids.is_empty() {
            return Ok(None);
        }
        if self.atomic.is_some() {
            return self
                .lease_next_event_delivery_host_cas(
                    owner,
                    lease_secs,
                    operation_id,
                    plugin_ids,
                    max_in_flight,
                    node_id,
                    due_by,
                )
                .await;
        }
        // In-process fallback for a store opened without an atomic backend
        // (local tools and tests). Hosts attach the database plugin's named
        // atomic operation above; an external adapter refuses this `begin()`.
        // It runs `READ COMMITTED` on PostgreSQL, so reads after the named
        // lock it takes see what committed while it waited.
        let txn = bookclerk_db_exec::begin_for_locks(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        match lease_next_event_delivery_on(
            &txn,
            self.leftover_in_process(),
            owner,
            lease_secs,
            plugin_ids,
            max_in_flight,
            node_id,
            due_by,
        )
        .await
        {
            Ok(row) => {
                txn.commit().await.map_err(LibraryError::Orm)?;
                Ok(row)
            }
            Err(err) => {
                let _ = txn.rollback().await;
                Err(err)
            }
        }
    }

    /// Host eligibility + per-row CAS through the guest atomic backend.
    #[allow(clippy::too_many_arguments)]
    async fn lease_next_event_delivery_host_cas(
        &self,
        owner: &str,
        lease_secs: u64,
        operation_id: &str,
        plugin_ids: &[String],
        max_in_flight: u32,
        node_id: &str,
        due_by: chrono::DateTime<Utc>,
    ) -> Result<Option<EventDeliveryRecord>> {
        let Some(atomic) = &self.atomic else {
            return Ok(None);
        };
        let mut page = claim_page_size();
        let now_s = Utc::now().to_rfc3339();
        let due_s = due_by.min(Utc::now()).to_rfc3339();
        sanitize_unknown_event_resource_class_on(&self.db, Some(self), &now_s).await?;
        let mut cursor: Option<(String, String)> = None;
        let mut catalog = NodeCatalog::default();
        loop {
            let mut query = event_deliveries::Entity::find()
                .filter(event_deliveries::Column::State.eq(STATE_PENDING))
                .filter(event_deliveries::Column::RunAfter.lte(due_s.clone()))
                .filter(event_deliveries::Column::PluginId.is_in(plugin_ids.to_vec()))
                .filter(event_deliveries::Column::ResourceClass.eq(EVENT_RESOURCE_CLASS_NETWORK));
            if let Some((created_at, id)) = &cursor {
                query = query.filter(claim_keyset_after(created_at, id));
            }
            let query = query
                .order_by_asc(event_deliveries::Column::CreatedAt)
                .order_by_asc(event_deliveries::Column::Id);
            // Suspended deliveries carry checkpoints of up to 64 KiB each, so
            // a full page may pass the adapter's result cap.
            let (candidates, fits) = shrink_on_large_result(page, |take| {
                let query = query.clone().limit(take);
                async move { query.all(&self.db).await.map_err(LibraryError::Orm) }
            })
            .await?;
            page = fits;
            if candidates.is_empty() {
                return Ok(None);
            }
            cursor = candidates
                .last()
                .map(|m| (m.created_at.clone(), m.id.clone()));
            let barriers = FifoBarriers::read(&self.db, &candidates, None).await?;
            for model in candidates {
                if barriers.blocks(&model) {
                    continue;
                }
                if !node_id.trim().is_empty()
                    && !delivery_matches_catalog(&self.db, &mut catalog, node_id, &model).await?
                {
                    continue;
                }
                let op = format!("{operation_id}:{}", model.id);
                let Some(fence) = atomic
                    .claim_event_delivery(
                        &model.id,
                        owner,
                        lease_secs,
                        &op,
                        &model.plugin_id,
                        &model.resource_class,
                        max_in_flight,
                    )
                    .await?
                else {
                    continue;
                };
                // A replayed receipt may name a lease that has since been
                // lost; the row then no longer matches its fence.
                match self.read_leased_event_delivery(&fence).await {
                    Ok(Some(row)) => return Ok(Some(row)),
                    Ok(None) => {}
                    Err(err) => {
                        // Nobody will run what this claim leased, so give it
                        // back rather than block its lane until the lease
                        // expires.
                        if let Err(release) = self
                            .release_unexecuted_event_delivery(&fence, model.resume_pending != 0)
                            .await
                        {
                            tracing::warn!(
                                delivery_id = %fence.delivery_id,
                                error = %release,
                                "could not release a delivery whose claim could not be read back"
                            );
                        }
                        return Err(err);
                    }
                }
            }
        }
    }

    /// [`Self::leased_event_delivery`], tried again after a failure: the
    /// claim has committed, so a passing fault here must not lose it.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when every try fails.
    async fn read_leased_event_delivery(
        &self,
        fence: &EventDeliveryFence,
    ) -> Result<Option<EventDeliveryRecord>> {
        for pause in CLAIM_READ_BACK_PAUSES {
            match self.leased_event_delivery(fence).await {
                Ok(row) => return Ok(row),
                Err(err) => {
                    tracing::debug!(
                        delivery_id = %fence.delivery_id,
                        error = %err,
                        "reading back a claimed delivery failed; trying again"
                    );
                    tokio::time::sleep(pause).await;
                }
            }
        }
        self.leased_event_delivery(fence).await
    }

    /// Reads the delivery `fence` leases, as long as the lease is held.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    async fn leased_event_delivery(
        &self,
        fence: &EventDeliveryFence,
    ) -> Result<Option<EventDeliveryRecord>> {
        event_deliveries::Entity::find_by_id(&fence.delivery_id)
            .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
            .filter(event_deliveries::Column::LeaseOwner.eq(&fence.owner))
            .filter(event_deliveries::Column::LeaseGeneration.eq(fence.generation))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_delivery)
            .transpose()
    }

    /// Release a claimed row when this node’s catalog cannot handle it.
    ///
    /// Kept for tests that exercise catalog mismatch after a local SeaORM claim.
    /// Production claim filters eligibility in the host before CAS.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn release_if_incompatible_local_catalog(
        &self,
        node_id: &str,
        claimed: Option<EventDeliveryRecord>,
    ) -> Result<Option<EventDeliveryRecord>> {
        let Some(row) = claimed else {
            return Ok(None);
        };
        if node_id.trim().is_empty() {
            return Ok(Some(row));
        }
        if self.delivery_matches_node_catalog(node_id, &row).await? {
            return Ok(Some(row));
        }
        let restore_resume = row.checkpoint_json.is_some();
        self.release_unexecuted_event_delivery(&row.fence(), restore_resume)
            .await?;
        Ok(None)
    }

    #[cfg(any(test, feature = "test-support"))]
    async fn delivery_matches_node_catalog(
        &self,
        node_id: &str,
        row: &EventDeliveryRecord,
    ) -> Result<bool> {
        let Some(event) = self.get_domain_event(&row.event_id).await? else {
            return Ok(false);
        };
        let Some(subs) = node_plugin_subscriptions(&self.db, node_id, &row.plugin_id).await? else {
            return Ok(false);
        };
        Ok(subs.iter().any(|s| subscription_matches_event(s, &event)))
    }

    /// Return a claimed delivery to `pending` without consuming an attempt.
    ///
    /// Used when this worker cannot execute the subscriber (plugin not loaded).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn release_unexecuted_event_delivery(
        &self,
        fence: &EventDeliveryFence,
        restore_resume: bool,
    ) -> Result<bool> {
        let now = now_str();
        let mut update = event_deliveries::Entity::update_many()
            .col_expr(
                event_deliveries::Column::State,
                sea_orm::sea_query::Expr::value(STATE_PENDING),
            )
            .col_expr(
                event_deliveries::Column::LeaseOwner,
                sea_orm::sea_query::Expr::value(Option::<String>::None),
            )
            .col_expr(
                event_deliveries::Column::LeaseExpiresAt,
                sea_orm::sea_query::Expr::value(Option::<String>::None),
            )
            .col_expr(
                event_deliveries::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now),
            );
        if restore_resume {
            update = update.col_expr(
                event_deliveries::Column::ResumePending,
                sea_orm::sea_query::Expr::value(1i64),
            );
        } else {
            update = update.col_expr(
                event_deliveries::Column::AttemptCount,
                sea_orm::sea_query::Expr::cust(
                    "CASE WHEN attempt_count > 0 THEN attempt_count - 1 ELSE 0 END",
                ),
            );
        }
        let res = self
            .exec_bumped(
                update
                    .filter(event_deliveries::Column::Id.eq(&fence.delivery_id))
                    .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
                    .filter(event_deliveries::Column::LeaseOwner.eq(&fence.owner))
                    .filter(event_deliveries::Column::LeaseGeneration.eq(fence.generation)),
                LiveTopic::Deliveries,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Refresh the lease when `fence` still owns the running generation.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn heartbeat_event_delivery(
        &self,
        fence: &EventDeliveryFence,
        lease_secs: u64,
    ) -> Result<bool> {
        let now = Utc::now();
        let res = self
            .exec_bumped(
                event_deliveries::Entity::update_many()
                    .col_expr(
                        event_deliveries::Column::LeaseExpiresAt,
                        sea_orm::sea_query::Expr::value(Some(
                            (now + Duration::seconds(i64::try_from(lease_secs).unwrap_or(60)))
                                .to_rfc3339(),
                        )),
                    )
                    .col_expr(
                        event_deliveries::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now.to_rfc3339()),
                    )
                    .filter(event_deliveries::Column::Id.eq(&fence.delivery_id))
                    .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
                    .filter(event_deliveries::Column::LeaseOwner.eq(&fence.owner))
                    .filter(event_deliveries::Column::LeaseGeneration.eq(fence.generation)),
                LiveTopic::Deliveries,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Mark a fenced delivery `acked`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn ack_event_delivery(&self, fence: &EventDeliveryFence) -> Result<bool> {
        finalize_delivery(self, fence, STATE_ACKED, Some("ack"), None).await
    }

    /// Replaces the payload of event `event_id` on queue `queue_name` with
    /// `{}`, once it has been handled, so a message whose payload is only
    /// useful while in flight does not stay in the outbox until retention
    /// prunes it. The row, its deliveries and their outcome are kept.
    ///
    /// # Arguments
    ///
    /// * `event_id` - The event's id.
    /// * `queue_name` - The queue it was published on; an event on any
    ///   other queue is left alone.
    ///
    /// # Returns
    ///
    /// Whether a payload was replaced.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn clear_event_payload(&self, event_id: &str, queue_name: &str) -> Result<bool> {
        let res = domain_events::Entity::update_many()
            .col_expr(
                domain_events::Column::Payload,
                sea_orm::sea_query::Expr::value("{}"),
            )
            .filter(domain_events::Column::Id.eq(event_id))
            .filter(domain_events::Column::QueueName.eq(queue_name))
            .filter(domain_events::Column::Payload.ne("{}"))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(res.rows_affected == 1)
    }

    /// Mark a fenced delivery permanently `rejected`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn reject_event_delivery(
        &self,
        fence: &EventDeliveryFence,
        reason: &str,
    ) -> Result<bool> {
        finalize_delivery(self, fence, STATE_REJECTED, Some("reject"), Some(reason)).await
    }

    /// Mark a fenced delivery `expired`: what it was to carry is no longer
    /// kept, so there is nothing to handle, retry or look into.
    ///
    /// # Returns
    ///
    /// Whether the fence still held the delivery.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn expire_event_delivery(&self, fence: &EventDeliveryFence) -> Result<bool> {
        finalize_delivery(self, fence, STATE_EXPIRED, None, None).await
    }

    /// Mark a fenced delivery `dead_letter`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn dead_letter_event_delivery(
        &self,
        fence: &EventDeliveryFence,
        reason: &str,
    ) -> Result<bool> {
        let ok = finalize_delivery(
            self,
            fence,
            STATE_DEAD_LETTER,
            Some("dead_letter"),
            Some(reason),
        )
        .await?;
        if ok {
            bump_event_stats(&self.db, self.leftover_in_process(), 0, 0, 1, None, None).await?;
        }
        Ok(ok)
    }

    /// Return a fenced delivery to `pending` with backoff (retryable handler).
    ///
    /// When `attempt_count` has already reached `max_attempts`, the delivery is
    /// dead-lettered instead of looping forever on a guest that keeps returning
    /// retry.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn retry_event_delivery(
        &self,
        fence: &EventDeliveryFence,
        run_after: chrono::DateTime<Utc>,
        reason: &str,
    ) -> Result<bool> {
        let Some(row) = event_deliveries::Entity::find_by_id(&fence.delivery_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        if row.state != STATE_RUNNING
            || row.lease_owner.as_deref() != Some(fence.owner.as_str())
            || row.lease_generation != fence.generation
        {
            return Ok(false);
        }
        if row.attempt_count >= row.max_attempts {
            return self
                .dead_letter_event_delivery(
                    fence,
                    &format!(
                        "retry exhausted after {} attempts: {reason}",
                        row.attempt_count
                    ),
                )
                .await;
        }
        let now = now_str();
        let res = self
            .exec_bumped(
                event_deliveries::Entity::update_many()
                    .col_expr(
                        event_deliveries::Column::State,
                        sea_orm::sea_query::Expr::value(STATE_PENDING),
                    )
                    .col_expr(
                        event_deliveries::Column::RunAfter,
                        sea_orm::sea_query::Expr::value(run_after.to_rfc3339()),
                    )
                    .col_expr(
                        event_deliveries::Column::LeaseOwner,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        event_deliveries::Column::LeaseExpiresAt,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        event_deliveries::Column::ErrorMessage,
                        sea_orm::sea_query::Expr::value(Some(reason.to_string())),
                    )
                    .col_expr(
                        event_deliveries::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now),
                    )
                    .filter(event_deliveries::Column::Id.eq(&fence.delivery_id))
                    .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
                    .filter(event_deliveries::Column::LeaseOwner.eq(&fence.owner))
                    .filter(event_deliveries::Column::LeaseGeneration.eq(fence.generation)),
                LiveTopic::Deliveries,
                Bump::Always,
            )
            .await?;
        if res == 1 {
            bump_event_stats(&self.db, self.leftover_in_process(), 1, 0, 0, None, None).await?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Suspend a fenced delivery (checkpoint + wake) without burning an attempt.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    #[allow(clippy::too_many_arguments)]
    pub async fn suspend_event_delivery(
        &self,
        fence: &EventDeliveryFence,
        checkpoint_json: &str,
        checkpoint_schema_version: i64,
        wake_at: chrono::DateTime<Utc>,
        wake_event_type: &str,
        wake_filter_json: &str,
        wake_grants_json: &str,
    ) -> Result<bool> {
        if checkpoint_json.len() > 65_536 {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "event checkpoint of {} bytes exceeds 65536",
                checkpoint_json.len()
            )));
        }
        let wake_event_type = wake_event_type.trim();
        if !wake_event_type.is_empty() {
            validate_wake_event_type(wake_event_type)?;
        }
        let wake_filter_json = wake_filter_json.trim();
        if !wake_filter_json.is_empty() {
            let parsed: serde_json::Value =
                serde_json::from_str(wake_filter_json).map_err(|err| {
                    LibraryError::Other(anyhow::anyhow!("wake filter JSON is invalid: {err}"))
                })?;
            if !parsed.is_object() {
                return Err(LibraryError::Other(anyhow::anyhow!(
                    "wake filter JSON must be an object"
                )));
            }
        }
        let now = Utc::now();
        let Some(row) = event_deliveries::Entity::find_by_id(&fence.delivery_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        if row.state != STATE_RUNNING
            || row.lease_owner.as_deref() != Some(fence.owner.as_str())
            || row.lease_generation != fence.generation
        {
            return Ok(false);
        }
        let run_after = if !wake_event_type.is_empty() && wake_at.timestamp_millis() <= 0 {
            EVENT_WAKE_FAR_FUTURE.to_string()
        } else {
            wake_at.to_rfc3339()
        };
        let res = self
            .exec_bumped(
                event_deliveries::Entity::update_many()
                    .col_expr(
                        event_deliveries::Column::State,
                        sea_orm::sea_query::Expr::value(STATE_PENDING),
                    )
                    .col_expr(
                        event_deliveries::Column::RunAfter,
                        sea_orm::sea_query::Expr::value(run_after),
                    )
                    .col_expr(
                        event_deliveries::Column::CheckpointJson,
                        sea_orm::sea_query::Expr::value(Some(checkpoint_json.to_string())),
                    )
                    .col_expr(
                        event_deliveries::Column::CheckpointSchemaVersion,
                        sea_orm::sea_query::Expr::value(checkpoint_schema_version),
                    )
                    .col_expr(
                        event_deliveries::Column::InvocationSequence,
                        sea_orm::sea_query::Expr::value(row.invocation_sequence + 1),
                    )
                    .col_expr(
                        event_deliveries::Column::ResumePending,
                        sea_orm::sea_query::Expr::value(1i64),
                    )
                    .col_expr(
                        event_deliveries::Column::WakeEventType,
                        sea_orm::sea_query::Expr::value(wake_event_type.to_string()),
                    )
                    .col_expr(
                        event_deliveries::Column::WakeFilterJson,
                        sea_orm::sea_query::Expr::value(wake_filter_json.to_string()),
                    )
                    .col_expr(
                        event_deliveries::Column::WakeGrantsJson,
                        sea_orm::sea_query::Expr::value(wake_grants_json.to_string()),
                    )
                    .col_expr(
                        event_deliveries::Column::LeaseOwner,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        event_deliveries::Column::LeaseExpiresAt,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        event_deliveries::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now.to_rfc3339()),
                    )
                    .filter(event_deliveries::Column::Id.eq(&fence.delivery_id))
                    .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
                    .filter(event_deliveries::Column::LeaseOwner.eq(&fence.owner))
                    .filter(event_deliveries::Column::LeaseGeneration.eq(fence.generation)),
                LiveTopic::Deliveries,
                Bump::Always,
            )
            .await?;
        if res == 1 {
            bump_event_stats(&self.db, self.leftover_in_process(), 0, 1, 0, None, None).await?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Fail a running delivery: retry with backoff or dead-letter at max attempts.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn fail_event_delivery(
        &self,
        fence: &EventDeliveryFence,
        reason: &str,
    ) -> Result<bool> {
        let Some(row) = event_deliveries::Entity::find_by_id(&fence.delivery_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        if row.state != STATE_RUNNING
            || row.lease_owner.as_deref() != Some(fence.owner.as_str())
            || row.lease_generation != fence.generation
        {
            return Ok(false);
        }
        if row.attempt_count >= row.max_attempts {
            return self.dead_letter_event_delivery(fence, reason).await;
        }
        let run_after = job_backoff_run_after(row.attempt_count, Utc::now());
        self.retry_event_delivery(fence, run_after, reason).await
    }

    /// Reclaim expired running deliveries back to `pending`.
    ///
    /// Rows with `cancel_requested` become `rejected` instead of pending so an
    /// operator cancel survives a worker crash. A stored checkpoint restores
    /// `resume_pending` so a crash during resume does not consume an attempt.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn reclaim_expired_event_deliveries(&self) -> Result<u32> {
        let now = Utc::now();
        let now_s = now.to_rfc3339();
        let expired = Condition::any()
            .add(event_deliveries::Column::LeaseExpiresAt.is_null())
            .add(event_deliveries::Column::LeaseExpiresAt.lte(now_s.clone()));
        // A busy consumer checks before every claim. Avoid taking two
        // write transactions when no lease is due. The updates below
        // still recheck expiry and cancellation after a racing heartbeat.
        if event_deliveries::Entity::find()
            .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
            .filter(expired.clone())
            .into_column::<String, _>(event_deliveries::Column::Id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .is_none()
        {
            return Ok(0);
        }
        let cancelled = self
            .exec_bumped(
                event_deliveries::Entity::update_many()
                    .col_expr(
                        event_deliveries::Column::State,
                        sea_orm::sea_query::Expr::value(STATE_REJECTED),
                    )
                    .col_expr(
                        event_deliveries::Column::Outcome,
                        sea_orm::sea_query::Expr::value(Some("reject".to_string())),
                    )
                    .col_expr(
                        event_deliveries::Column::ErrorMessage,
                        sea_orm::sea_query::Expr::value(Some("cancelled by operator".to_string())),
                    )
                    .col_expr(
                        event_deliveries::Column::LeaseOwner,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        event_deliveries::Column::LeaseExpiresAt,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        event_deliveries::Column::CancelRequested,
                        sea_orm::sea_query::Expr::value(0i64),
                    )
                    .col_expr(
                        event_deliveries::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now_s.clone()),
                    )
                    .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
                    .filter(event_deliveries::Column::CancelRequested.eq(1i64))
                    .filter(expired.clone()),
                LiveTopic::Deliveries,
                Bump::Stamped(now_s.clone()),
            )
            .await?;
        let res = self
            .exec_bumped(
                event_deliveries::Entity::update_many()
                    .col_expr(
                        event_deliveries::Column::State,
                        sea_orm::sea_query::Expr::value(STATE_PENDING),
                    )
                    .col_expr(
                        event_deliveries::Column::LeaseOwner,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        event_deliveries::Column::LeaseExpiresAt,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        event_deliveries::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now_s.clone()),
                    )
                    .col_expr(
                        event_deliveries::Column::ResumePending,
                        sea_orm::sea_query::Expr::cust(
                            "CASE WHEN checkpoint_json IS NOT NULL THEN 1 ELSE resume_pending END",
                        ),
                    )
                    .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
                    .filter(expired),
                LiveTopic::Deliveries,
                Bump::Stamped(now_s.clone()),
            )
            .await?;
        if res > 0 {
            bump_event_stats(
                &self.db,
                self.leftover_in_process(),
                i64::try_from(res).unwrap_or(0),
                0,
                0,
                None,
                None,
            )
            .await?;
        }
        Ok(u32::try_from(cancelled + res).unwrap_or(u32::MAX))
    }

    /// Load one event envelope.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn get_domain_event(&self, id: &str) -> Result<Option<DomainEventRecord>> {
        domain_events::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_event)
            .transpose()
    }

    /// Load one delivery.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn get_event_delivery(&self, id: &str) -> Result<Option<EventDeliveryRecord>> {
        event_deliveries::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_delivery)
            .transpose()
    }

    /// Recent outbox events, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_domain_events(&self, limit: u64) -> Result<Vec<DomainEventRecord>> {
        crate::store::keyset::read_keyset_limit(
            self,
            domain_events::Entity::find(),
            &[domain_events::Column::CreatedAt, domain_events::Column::Id],
            crate::store::keyset::KeyOrder::Descending,
            limit,
        )
        .await?
        .into_iter()
        .map(map_event)
        .collect()
    }

    /// Recent outbox rows on one queue, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_domain_events_for_queue(
        &self,
        queue_name: &str,
        limit: u64,
    ) -> Result<Vec<DomainEventRecord>> {
        crate::store::keyset::read_keyset_limit(
            self,
            domain_events::Entity::find()
                .filter(domain_events::Column::QueueName.eq(queue_name_or_bus(queue_name))),
            &[domain_events::Column::CreatedAt, domain_events::Column::Id],
            crate::store::keyset::KeyOrder::Descending,
            limit,
        )
        .await?
        .into_iter()
        .map(map_event)
        .collect()
    }

    /// Distinct queue names that hold at least one outbox row, sorted.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_queue_names(&self) -> Result<Vec<String>> {
        let names: Vec<String> = domain_events::Entity::find()
            .distinct()
            .order_by_asc(domain_events::Column::QueueName)
            .into_column(domain_events::Column::QueueName)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(names)
    }

    /// Delivery rows on one queue in `state`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn count_queue_deliveries(&self, queue_name: &str, state: &str) -> Result<i64> {
        let n = super::lock_retry::retry_read_lock(|| async {
            event_deliveries::Entity::find()
                .filter(event_deliveries::Column::QueueName.eq(queue_name_or_bus(queue_name)))
                .filter(event_deliveries::Column::State.eq(state))
                .count(&self.db)
                .await
                .map_err(LibraryError::from_db_err)
        })
        .await?;
        i64::try_from(n).map_err(|err| LibraryError::Other(anyhow::anyhow!(err.to_string())))
    }

    /// Deliveries filtered by optional state and queue, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_event_deliveries_for_queue(
        &self,
        queue_name: &str,
        state: Option<&str>,
        limit: u64,
    ) -> Result<Vec<EventDeliveryRecord>> {
        let mut q = event_deliveries::Entity::find()
            .filter(event_deliveries::Column::QueueName.eq(queue_name_or_bus(queue_name)));
        if let Some(state) = state {
            q = q.filter(event_deliveries::Column::State.eq(state));
        }
        q.order_by_desc(event_deliveries::Column::UpdatedAt)
            .limit(limit)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_delivery)
            .collect()
    }

    /// Deliveries filtered by optional state, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_event_deliveries(
        &self,
        state: Option<&str>,
        limit: u64,
    ) -> Result<Vec<EventDeliveryRecord>> {
        let mut q = event_deliveries::Entity::find();
        if let Some(state) = state {
            q = q.filter(event_deliveries::Column::State.eq(state));
        }
        q.order_by_desc(event_deliveries::Column::UpdatedAt)
            .limit(limit)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_delivery)
            .collect()
    }

    /// Deliveries that are not finished: the newest `limit` dead-lettered
    /// ones, then the newest `limit` pending or running ones. Neither a busy
    /// queue nor finished deliveries push a dead letter off the list.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn list_open_event_deliveries(&self, limit: u64) -> Result<Vec<EventDeliveryRecord>> {
        let mut open = Vec::new();
        for states in [&[STATE_DEAD_LETTER][..], &[STATE_PENDING, STATE_RUNNING]] {
            let rows = event_deliveries::Entity::find()
                .filter(event_deliveries::Column::State.is_in(states.iter().copied()))
                .order_by_desc(event_deliveries::Column::UpdatedAt)
                .limit(limit)
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            for row in rows {
                open.push(map_delivery(row)?);
            }
        }
        Ok(open)
    }

    /// Re-queue a dead-lettered delivery for operator retry.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn retry_dead_letter_delivery(&self, id: &str) -> Result<bool> {
        let now = now_str();
        let res = self
            .exec_bumped(
                event_deliveries::Entity::update_many()
                    .col_expr(
                        event_deliveries::Column::State,
                        sea_orm::sea_query::Expr::value(STATE_PENDING),
                    )
                    .col_expr(
                        event_deliveries::Column::RunAfter,
                        sea_orm::sea_query::Expr::value(now.clone()),
                    )
                    .col_expr(
                        event_deliveries::Column::Outcome,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        event_deliveries::Column::ErrorMessage,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        event_deliveries::Column::AttemptCount,
                        sea_orm::sea_query::Expr::value(0i64),
                    )
                    .col_expr(
                        event_deliveries::Column::ResumePending,
                        sea_orm::sea_query::Expr::value(0i64),
                    )
                    .col_expr(
                        event_deliveries::Column::InvocationSequence,
                        sea_orm::sea_query::Expr::value(0i64),
                    )
                    .col_expr(
                        event_deliveries::Column::CheckpointJson,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        event_deliveries::Column::CheckpointSchemaVersion,
                        sea_orm::sea_query::Expr::value(0i64),
                    )
                    .col_expr(
                        event_deliveries::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now),
                    )
                    .filter(event_deliveries::Column::Id.eq(id))
                    .filter(event_deliveries::Column::State.eq(STATE_DEAD_LETTER)),
                LiveTopic::Deliveries,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Operator acknowledge: mark a dead-letter as rejected (no further retry).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn acknowledge_dead_letter_delivery(&self, id: &str) -> Result<bool> {
        let now = now_str();
        let res = self
            .exec_bumped(
                event_deliveries::Entity::update_many()
                    .col_expr(
                        event_deliveries::Column::State,
                        sea_orm::sea_query::Expr::value(STATE_REJECTED),
                    )
                    .col_expr(
                        event_deliveries::Column::Outcome,
                        sea_orm::sea_query::Expr::value(Some("ack".to_string())),
                    )
                    .col_expr(
                        event_deliveries::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now),
                    )
                    .filter(event_deliveries::Column::Id.eq(id))
                    .filter(event_deliveries::Column::State.eq(STATE_DEAD_LETTER)),
                LiveTopic::Deliveries,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Count deliveries in `state`.
    ///
    /// A peer writer on the same SQLite file can make this read return
    /// `SQLITE_BUSY`. The read is repeated until the lock clears or the
    /// attempt budget is spent. `state` is unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails for a reason other
    /// than file-lock contention, and [`LibraryError::Unavailable`] when the
    /// lock is still held after the retries.
    pub async fn count_event_deliveries(&self, state: &str) -> Result<i64> {
        let n = super::lock_retry::retry_read_lock(|| async {
            event_deliveries::Entity::find()
                .filter(event_deliveries::Column::State.eq(state))
                .count(&self.db)
                .await
                .map_err(LibraryError::from_db_err)
        })
        .await?;
        i64::try_from(n).map_err(|err| LibraryError::Other(anyhow::anyhow!(err.to_string())))
    }

    /// Operator-visible delivery-queue counters (pending vs suspended split).
    ///
    /// Each read waits out a peer SQLite file lock the same way
    /// [`Self::count_event_deliveries`] does.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails for a reason other than
    /// file-lock contention, and [`LibraryError::Unavailable`] when a lock is
    /// still held after the retries.
    pub async fn event_delivery_metrics(&self) -> Result<EventDeliveryMetrics> {
        // One batch of one-row reads, so the counters cost one round trip
        // and fit an adapter that returns a single row per statement. Each
        // count of a state is answered from the state's index.
        let count = |state: &str| {
            batch::query(
                "SELECT COUNT(*) AS n FROM event_deliveries WHERE state = ?",
                vec![batch::text(state)],
                1,
            )
        };
        let reads = vec![
            batch::query(
                "SELECT COUNT(*) AS n, COUNT(checkpoint_json) AS suspended, \
                 MIN(created_at) AS oldest FROM event_deliveries WHERE state = ?",
                vec![batch::text(STATE_PENDING)],
                1,
            ),
            count(STATE_RUNNING),
            count(STATE_DEAD_LETTER),
            count(STATE_ACKED),
        ];
        let reply = super::lock_retry::retry_read_lock(|| async {
            self.execute_host_batch(batch::request(
                &format!("event-metrics-read-{}", Uuid::new_v4()),
                reads.clone(),
            ))
            .await
        })
        .await?;
        let cell = |statement: usize, column: usize| {
            reply
                .statements
                .get(statement)
                .and_then(|answer| answer.rows.first())
                .and_then(|row| row.values.get(column))
        };
        let number = |statement: usize, column: usize| match cell(statement, column) {
            Some(DbValue::Int64(n)) => *n,
            None
            | Some(
                DbValue::Null(_)
                | DbValue::Boolean(_)
                | DbValue::Float64(_)
                | DbValue::Text(_)
                | DbValue::Bytes(_),
            ) => 0,
        };
        let (pending_all, suspended) = (number(0, 0), number(0, 1));
        let oldest_pending_age_secs = match cell(0, 2) {
            Some(DbValue::Text(created)) => {
                Some((Utc::now() - parse_dt(created)).num_seconds().max(0))
            }
            None
            | Some(
                DbValue::Null(_)
                | DbValue::Boolean(_)
                | DbValue::Int64(_)
                | DbValue::Float64(_)
                | DbValue::Bytes(_),
            ) => None,
        };
        let stats = super::lock_retry::retry_read_lock(|| async {
            ensure_event_outbox_stats(&self.db).await
        })
        .await?;
        let dispatch_latency_ms_avg = if stats.dispatch_count > 0 {
            Some(stats.dispatch_latency_ms_sum / stats.dispatch_count)
        } else {
            None
        };
        let handler_latency_ms_avg = if stats.handler_count > 0 {
            Some(stats.handler_latency_ms_sum / stats.handler_count)
        } else {
            None
        };
        Ok(EventDeliveryMetrics {
            pending: (pending_all - suspended).max(0),
            running: number(1, 0),
            suspended,
            dead_letter: number(2, 0),
            acked: number(3, 0),
            oldest_pending_age_secs,
            retries_total: stats.retries_total,
            suspensions_total: stats.suspensions_total,
            dead_letters_total: stats.dead_letters_total,
            dispatch_latency_ms_avg,
            handler_latency_ms_avg,
        })
    }

    /// Record one `onEvent` duration sample.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    pub async fn record_event_handler_latency(&self, duration_ms: i64) -> Result<()> {
        bump_event_stats(
            &self.db,
            self.leftover_in_process(),
            0,
            0,
            0,
            None,
            Some(duration_ms.max(0)),
        )
        .await
    }

    /// Outbox envelopes in `dispatch_state`, oldest first.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_domain_events_by_dispatch_state(
        &self,
        dispatch_state: &str,
        limit: u64,
    ) -> Result<Vec<DomainEventRecord>> {
        domain_events::Entity::find()
            .filter(domain_events::Column::DispatchState.eq(dispatch_state))
            .order_by_asc(domain_events::Column::CreatedAt)
            .order_by_asc(domain_events::Column::Id)
            .limit(limit)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_event)
            .collect()
    }

    /// Dispatched events newer than `created_after`, after optional `(created_at, id)` cursor.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_dispatched_events_page(
        &self,
        created_after: &str,
        after: Option<(&str, &str)>,
        limit: u64,
    ) -> Result<Vec<DomainEventRecord>> {
        let mut q = domain_events::Entity::find()
            .filter(domain_events::Column::DispatchState.eq(STATE_DISPATCHED))
            .filter(domain_events::Column::CreatedAt.gt(created_after.to_string()));
        if let Some((created_at, id)) = after {
            q = q.filter(
                Condition::any()
                    .add(domain_events::Column::CreatedAt.gt(created_at.to_string()))
                    .add(
                        Condition::all()
                            .add(domain_events::Column::CreatedAt.eq(created_at.to_string()))
                            .add(domain_events::Column::Id.gt(id.to_string())),
                    ),
            );
        }
        crate::store::keyset::read_keyset_limit(
            self,
            q,
            &[domain_events::Column::CreatedAt, domain_events::Column::Id],
            crate::store::keyset::KeyOrder::Ascending,
            limit,
        )
        .await?
        .into_iter()
        .map(map_event)
        .collect()
    }

    /// Heartbeat one node's plugin registration (does not delete other nodes).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    pub async fn upsert_event_subscriber(
        &self,
        node_id: &str,
        plugin_id: &str,
        subscriptions: &[EventCatalogSubscription],
        enabled: bool,
    ) -> Result<()> {
        self.upsert_event_subscriber_at(node_id, plugin_id, subscriptions, enabled, Utc::now())
            .await
    }

    /// Heartbeat one node's plugin registration at an explicit timestamp.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    pub async fn upsert_event_subscriber_at(
        &self,
        node_id: &str,
        plugin_id: &str,
        subscriptions: &[EventCatalogSubscription],
        enabled: bool,
        heartbeat_at: chrono::DateTime<Utc>,
    ) -> Result<()> {
        let node_id = node_id.trim();
        let plugin_id = plugin_id.trim();
        if node_id.is_empty() || plugin_id.is_empty() {
            return Ok(());
        }
        let json = serde_json::to_string(subscriptions).unwrap_or_else(|_| "[]".into());
        let model = event_subscriber_nodes::ActiveModel {
            node_id: Set(node_id.to_string()),
            plugin_id: Set(plugin_id.to_string()),
            subscriptions_json: Set(json),
            enabled: Set(i64::from(enabled)),
            heartbeat_at: Set(heartbeat_at.to_rfc3339()),
        };
        event_subscriber_nodes::Entity::insert(model)
            .on_conflict(
                sea_orm::sea_query::OnConflict::columns([
                    event_subscriber_nodes::Column::NodeId,
                    event_subscriber_nodes::Column::PluginId,
                ])
                .update_columns([
                    event_subscriber_nodes::Column::SubscriptionsJson,
                    event_subscriber_nodes::Column::Enabled,
                    event_subscriber_nodes::Column::HeartbeatAt,
                ])
                .to_owned(),
            )
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        tracing::trace!(node_id, catalog_upserts = 1, "registered event subscriber");
        Ok(())
    }

    /// Extends the liveness of the specified, verified members on one node.
    /// Returns how many rows still exist, so the caller can repair a missing row.
    ///
    /// # Errors
    ///
    /// Returns the database error if any bounded update fails.
    pub async fn renew_event_subscribers(&self, node: &str, members: &[String]) -> Result<u64> {
        let room = usize::try_from(self.max_binds.saturating_sub(2))
            .unwrap_or(1)
            .max(1);
        let now = now_str();
        let mut count = 0;
        for chunk in members.chunks(room) {
            let renewed = event_subscriber_nodes::Entity::update_many()
                .col_expr(
                    event_subscriber_nodes::Column::HeartbeatAt,
                    Expr::value(now.clone()),
                )
                .filter(event_subscriber_nodes::Column::NodeId.eq(node))
                .filter(event_subscriber_nodes::Column::PluginId.is_in(chunk.iter().cloned()))
                .exec(&self.db)
                .await
                .map_err(LibraryError::Orm)?
                .rows_affected;
            tracing::trace!(
                node_id = node,
                catalog_heartbeat_writes = 1,
                catalog_rows_renewed = renewed,
                "renewed event catalog"
            );
            count += renewed;
        }
        Ok(count)
    }

    /// Live catalog collapsed by `plugin_id` using the default heartbeat TTL.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_live_event_subscribers(&self) -> Result<Vec<EventSubscriberCatalogRecord>> {
        self.list_live_event_subscribers_with_ttl(EVENT_SUBSCRIBER_HEARTBEAT_TTL_SECS)
            .await
    }

    /// Live catalog collapsed by `plugin_id` for a custom heartbeat TTL.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_live_event_subscribers_with_ttl(
        &self,
        ttl_secs: i64,
    ) -> Result<Vec<EventSubscriberCatalogRecord>> {
        let rows = self.list_live_event_subscriber_nodes(ttl_secs).await?;
        Ok(collapse_live_subscriber_nodes(&rows))
    }

    /// Live per-node rows whose heartbeat is within `ttl_secs`.
    ///
    /// Read in pages of the adapter's `maxResultRows`, keyed by
    /// `(plugin_id, node_id)`, so a catalog larger than one result still
    /// reads on an adapter that does not paginate for the host.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_live_event_subscriber_nodes(
        &self,
        ttl_secs: i64,
    ) -> Result<Vec<EventSubscriberNodeRecord>> {
        let cutoff = (Utc::now() - Duration::seconds(ttl_secs.max(1))).to_rfc3339();
        let page = u64::from(self.max_result_rows.max(1));
        let mut out = Vec::new();
        let mut after: Option<(String, String)> = None;
        loop {
            let mut query = event_subscriber_nodes::Entity::find()
                .filter(event_subscriber_nodes::Column::HeartbeatAt.gte(cutoff.clone()));
            if let Some((plugin_id, node_id)) = &after {
                query = query.filter(
                    Condition::any()
                        .add(event_subscriber_nodes::Column::PluginId.gt(plugin_id.clone()))
                        .add(
                            Condition::all()
                                .add(event_subscriber_nodes::Column::PluginId.eq(plugin_id.clone()))
                                .add(event_subscriber_nodes::Column::NodeId.gt(node_id.clone())),
                        ),
                );
            }
            let rows = query
                .order_by_asc(event_subscriber_nodes::Column::PluginId)
                .order_by_asc(event_subscriber_nodes::Column::NodeId)
                .limit(page)
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            let full = u64::try_from(rows.len()).unwrap_or(u64::MAX) >= page;
            after = rows
                .last()
                .map(|row| (row.plugin_id.clone(), row.node_id.clone()));
            for row in rows {
                out.push(map_node_row(row)?);
            }
            if !full || after.is_none() {
                return Ok(out);
            }
        }
    }

    /// Create deliveries from the live catalog for one event.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    pub async fn dispatch_catalog_matches(
        &self,
        event: &DomainEventRecord,
        operation_id: &str,
    ) -> Result<u32> {
        let catalog = self.list_live_event_subscribers().await?;
        let subs = catalog_subscribers_for_event(&catalog, event);
        self.dispatch_event_deliveries(&event.id, &subs, operation_id)
            .await
    }

    /// Dispatched events in the retention window missing a delivery for `plugin_id`.
    ///
    /// Restricted to `event_types` the plugin actually subscribes to so unrelated
    /// types do not occupy the page. Up to `limit` events are read in pages
    /// of at most one reply's rows, each starting after the last event of
    /// the one before.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    #[doc(hidden)]
    pub async fn list_missing_dispatched_events_for_plugin(
        &self,
        plugin_id: &str,
        event_types: &[String],
        queues: &[String],
        created_after: &str,
        after: Option<(&str, &str)>,
        limit: u64,
    ) -> Result<Vec<DomainEventRecord>> {
        if (event_types.is_empty() && queues.is_empty()) || plugin_id.trim().is_empty() {
            return Ok(Vec::new());
        }
        let page = crate::store::keyset::result_page(self);
        let mut out = Vec::new();
        let mut cursor: Option<(String, String)> =
            after.map(|(created_at, id)| (created_at.to_string(), id.to_string()));
        loop {
            let read = u64::try_from(out.len()).unwrap_or(u64::MAX);
            let take = page.min(limit.saturating_sub(read));
            if take == 0 {
                return Ok(out);
            }
            let (named, models) = self
                .missing_dispatched_page(
                    plugin_id,
                    event_types,
                    queues,
                    created_after,
                    cursor.as_ref().map(|(at, id)| (at.as_str(), id.as_str())),
                    take,
                )
                .await?;
            if let Some(last) = models.last() {
                cursor = Some((last.created_at.clone(), last.id.clone()));
            }
            for model in models {
                out.push(map_event(model)?);
            }
            if named < take {
                return Ok(out);
            }
        }
    }

    /// One page of [`Self::list_missing_dispatched_events_for_plugin`]: at
    /// most `limit` events after `after`, in `(created_at, id)` order.
    ///
    /// # Returns
    ///
    /// How many event ids the page named, and the events still there.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    async fn missing_dispatched_page(
        &self,
        plugin_id: &str,
        event_types: &[String],
        queues: &[String],
        created_after: &str,
        after: Option<(&str, &str)>,
        limit: u64,
    ) -> Result<(u64, Vec<domain_events::Model>)> {
        let mut values: Vec<sea_orm::Value> = vec![created_after.to_string().into()];
        let mut scope: Vec<String> = Vec::new();
        if !event_types.is_empty() {
            let placeholders = vec!["?"; event_types.len()].join(", ");
            scope.push(format!(
                "(e.queue_name = '{CORE_EVENTS_QUEUE}' AND e.event_type IN ({placeholders}))"
            ));
            for event_type in event_types {
                values.push(event_type.clone().into());
            }
        }
        if !queues.is_empty() {
            let placeholders = vec!["?"; queues.len()].join(", ");
            scope.push(format!("e.queue_name IN ({placeholders})"));
            for queue in queues {
                values.push(queue.clone().into());
            }
        }
        let scope = scope.join(" OR ");
        let mut sql = format!(
            "SELECT e.id FROM domain_events e \
             WHERE e.dispatch_state = 'dispatched' \
               AND e.created_at > ? \
               AND ({scope}) \
               AND NOT EXISTS ( \
                 SELECT 1 FROM event_deliveries d \
                 WHERE d.event_id = e.id AND d.plugin_id = ? \
               )"
        );
        values.push(plugin_id.to_string().into());
        if let Some((created_at, id)) = after {
            sql.push_str(" AND (e.created_at > ? OR (e.created_at = ? AND e.id > ?))");
            values.push(created_at.to_string().into());
            values.push(created_at.to_string().into());
            values.push(id.to_string().into());
        }
        sql.push_str(" ORDER BY e.created_at ASC, e.id ASC LIMIT ?");
        values.push(i64::try_from(limit).unwrap_or(200).into());
        let max_rows = u32::try_from(limit).unwrap_or(200).max(1);
        let ids =
            query_host_sql_first_text(&self.db, self.leftover_in_process(), &sql, values, max_rows)
                .await?;
        let named = u64::try_from(ids.len()).unwrap_or(u64::MAX);
        if ids.is_empty() {
            return Ok((0, Vec::new()));
        }
        let models = crate::store::keyset::read_keyset(
            self,
            domain_events::Entity::find().filter(domain_events::Column::Id.is_in(ids.clone())),
            &[domain_events::Column::Id],
        )
        .await?;
        let mut by_id = std::collections::HashMap::new();
        for model in models {
            by_id.insert(model.id.clone(), model);
        }
        Ok((
            named,
            ids.into_iter().filter_map(|id| by_id.remove(&id)).collect(),
        ))
    }

    /// Late-join catalog deliveries for missing `(event_id, plugin_id)` pairs.
    ///
    /// Pages an anti-join of dispatched events in the retention window that
    /// lack a delivery for each live plugin. Unchanged catalogs with no missing
    /// pairs issue bounded empty `SELECT`s and **zero** dispatch writes.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read or write fails.
    pub async fn reconcile_catalog_deliveries(
        &self,
        created_after: chrono::DateTime<Utc>,
    ) -> Result<u32> {
        let catalog = self.list_live_event_subscribers().await?;
        let cutoff = created_after.to_rfc3339();
        let mut total = 0u32;
        for row in &catalog {
            if !row.enabled {
                continue;
            }
            let mut types: Vec<String> = row
                .subscriptions
                .iter()
                .filter(|s| !s.is_queue())
                .map(|s| s.event_type.clone())
                .collect();
            types.sort();
            types.dedup();
            let mut queues: Vec<String> = row
                .subscriptions
                .iter()
                .filter(|s| s.is_queue())
                .map(|s| s.queue_name().to_string())
                .collect();
            queues.sort();
            queues.dedup();
            if types.is_empty() && queues.is_empty() {
                continue;
            }
            let mut after: Option<(String, String)> = None;
            loop {
                let page = self
                    .list_missing_dispatched_events_for_plugin(
                        &row.plugin_id,
                        &types,
                        &queues,
                        &cutoff,
                        after.as_ref().map(|(c, i)| (c.as_str(), i.as_str())),
                        RECONCILE_PAGE,
                    )
                    .await?;
                if page.is_empty() {
                    break;
                }
                for event in &page {
                    if cleared_node_message(event) {
                        continue;
                    }
                    let subs = catalog_subscribers_for_event(std::slice::from_ref(row), event);
                    let Some(sub) = subs.into_iter().find(|s| s.plugin_id == row.plugin_id) else {
                        continue;
                    };
                    let op = format!("reconcile-{}-{}", event.id, sub.plugin_id);
                    total += self
                        .dispatch_event_deliveries(&event.id, std::slice::from_ref(&sub), &op)
                        .await?;
                }
                let Some(last) = page.last() else {
                    break;
                };
                after = Some((last.created_at.to_rfc3339(), last.id.clone()));
                if u64::try_from(page.len()).unwrap_or(RECONCILE_PAGE) < RECONCILE_PAGE {
                    break;
                }
            }
        }
        Ok(total)
    }

    /// Cancel a pending delivery or flag a running one for cooperative stop.
    ///
    /// Pending (including suspended) rows become `rejected`. Running rows set
    /// `cancel_requested` so the heartbeat loop aborts `onEvent`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn request_event_delivery_cancel(
        &self,
        id: &str,
    ) -> Result<Option<EventDeliveryRecord>> {
        for _ in 0..16 {
            let Some(model) = event_deliveries::Entity::find_by_id(id)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
            else {
                return Ok(None);
            };
            if model.state != STATE_PENDING && model.state != STATE_RUNNING {
                return Ok(Some(map_delivery(model)?));
            }
            if model.state == STATE_PENDING {
                let now = now_str();
                let res = self
                    .exec_bumped(
                        event_deliveries::Entity::update_many()
                            .col_expr(
                                event_deliveries::Column::State,
                                sea_orm::sea_query::Expr::value(STATE_REJECTED),
                            )
                            .col_expr(
                                event_deliveries::Column::Outcome,
                                sea_orm::sea_query::Expr::value(Some("reject".to_string())),
                            )
                            .col_expr(
                                event_deliveries::Column::ErrorMessage,
                                sea_orm::sea_query::Expr::value(Some(
                                    "cancelled by operator".to_string(),
                                )),
                            )
                            .col_expr(
                                event_deliveries::Column::CancelRequested,
                                sea_orm::sea_query::Expr::value(0i64),
                            )
                            .col_expr(
                                event_deliveries::Column::UpdatedAt,
                                sea_orm::sea_query::Expr::value(now),
                            )
                            .filter(event_deliveries::Column::Id.eq(id))
                            .filter(event_deliveries::Column::State.eq(STATE_PENDING)),
                        LiveTopic::Deliveries,
                        Bump::Always,
                    )
                    .await?;
                if res == 1 {
                    return self.get_event_delivery(id).await;
                }
                continue;
            }
            let res = self
                .exec_bumped(
                    event_deliveries::Entity::update_many()
                        .col_expr(
                            event_deliveries::Column::CancelRequested,
                            sea_orm::sea_query::Expr::value(1i64),
                        )
                        .col_expr(
                            event_deliveries::Column::UpdatedAt,
                            sea_orm::sea_query::Expr::value(now_str()),
                        )
                        .filter(event_deliveries::Column::Id.eq(id))
                        .filter(event_deliveries::Column::State.eq(STATE_RUNNING)),
                    LiveTopic::Deliveries,
                    Bump::Always,
                )
                .await?;
            if res == 1 {
                return self.get_event_delivery(id).await;
            }
        }
        self.get_event_delivery(id).await
    }

    /// True when a running delivery worker should abort after the current step.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn event_delivery_cancel_requested(&self, id: &str) -> Result<bool> {
        let Some(model) = event_deliveries::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        Ok(model.cancel_requested != 0)
    }

    /// Wake a suspended delivery: `run_after = now` and `resume_pending = 1`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn resume_event_delivery(&self, id: &str) -> Result<bool> {
        let now = now_str();
        let res = self
            .exec_bumped(
                event_deliveries::Entity::update_many()
                    .col_expr(
                        event_deliveries::Column::RunAfter,
                        sea_orm::sea_query::Expr::value(now.clone()),
                    )
                    .col_expr(
                        event_deliveries::Column::ResumePending,
                        sea_orm::sea_query::Expr::value(1i64),
                    )
                    .col_expr(
                        event_deliveries::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now),
                    )
                    .filter(event_deliveries::Column::Id.eq(id))
                    .filter(event_deliveries::Column::State.eq(STATE_PENDING))
                    .filter(event_deliveries::Column::CheckpointJson.is_not_null()),
                LiveTopic::Deliveries,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Expire deliveries that waited, due but never leased, past their
    /// consumer's retention period.
    ///
    /// This is the Cloudflare Queues message retention period applied per
    /// subscriber: a plugin instance that is deployed but not running stops
    /// accumulating work, and catches up from the event stream once it runs.
    /// A delivery is a candidate while it is `pending`, has never been
    /// leased (`attempt_count = 0`), and is not suspended or resuming. It
    /// expires once both its insert time and its `run_after` are older than
    /// the retention of the matching subscription in the live catalog
    /// (`message_retention_secs`, else
    /// [`EVENT_DELIVERY_DEFAULT_RETENTION_SECS`]), capped at
    /// `retention_days`; a subscriber with no live catalog row waits the
    /// full `retention_days`. The matching subscription is the first one of the
    /// subscriber that matches the parent event in full (queue, type, schema
    /// version and filter), as at dispatch. Host consumers (`host:` and node
    /// consumers) never expire and are left out of the scan. Expired rows stay
    /// until [`EventPruneStep::TerminalDeliveries`] removes them, so they
    /// record which events a subscriber missed. About 10 000
    /// candidates are examined per call (the budget is checked after each
    /// page, so the last page can go past it); the next call resumes where this one
    /// stopped and wraps around once it reaches the newest candidate.
    ///
    /// # Arguments
    ///
    /// * `retention_days` - The events retention window, which caps every
    ///   delivery retention.
    /// * `now` - The time the retention periods are measured back from.
    ///
    /// # Returns
    ///
    /// The number of deliveries moved to `expired`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read or the update fails.
    pub async fn expire_unleased_event_deliveries(
        &self,
        retention_days: u64,
        now: chrono::DateTime<Utc>,
    ) -> Result<u64> {
        self.expire_unleased_event_deliveries_bounded(retention_days, now, EXPIRE_MAX_ROWS)
            .await
    }

    /// [`Self::expire_unleased_event_deliveries`] examining at most
    /// `max_rows` candidates (at least one), in pages no larger than that.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read or the update fails.
    #[doc(hidden)]
    pub async fn expire_unleased_event_deliveries_bounded(
        &self,
        retention_days: u64,
        now: chrono::DateTime<Utc>,
        max_rows: usize,
    ) -> Result<u64> {
        let max_rows = max_rows.max(1);
        let cap_secs = i64::try_from(retention_days.saturating_mul(86_400)).unwrap_or(i64::MAX);
        let catalog = self.list_live_event_subscribers().await?;
        let retention = DeliveryRetention::new(&catalog, cap_secs);
        let shortest = (now - Duration::seconds(retention.shortest_secs())).to_rfc3339();
        let page = expire_page_size(self.max_binds, self.max_result_rows, max_rows);
        let now_s = now_str();
        let mut after = self
            .expire_cursor
            .lock()
            .map_or(None, |cursor| cursor.clone());
        let mut examined = 0usize;
        let mut expired = 0u64;
        loop {
            let mut query = event_deliveries::Entity::find()
                .filter(event_deliveries::Column::State.eq(STATE_PENDING))
                .filter(event_deliveries::Column::AttemptCount.eq(0i64))
                .filter(event_deliveries::Column::ResumePending.eq(0i64))
                .filter(event_deliveries::Column::CheckpointJson.is_null())
                .filter(event_deliveries::Column::CreatedAt.lte(shortest.clone()))
                .filter(event_deliveries::Column::RunAfter.lte(shortest.clone()))
                .filter(
                    event_deliveries::Column::PluginId.not_like(format!("{HOST_CONSUMER_PREFIX}%")),
                )
                .filter(event_deliveries::Column::PluginId.not_like(format!(
                    "{}%",
                    crate::store_support::node_queue::NODE_CONSUMER_PREFIX
                )));
            if let Some((created_at, id)) = &after {
                query = query.filter(claim_keyset_after(created_at, id));
            }
            let rows = query
                .order_by_asc(event_deliveries::Column::CreatedAt)
                .order_by_asc(event_deliveries::Column::Id)
                .limit(page)
                .all(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?;
            let Some(last) = rows.last() else {
                after = None;
                break;
            };
            after = Some((last.created_at.clone(), last.id.clone()));
            examined += rows.len();
            let event_ids: Vec<String> = rows.iter().map(|r| r.event_id.clone()).collect();
            let events: std::collections::HashMap<String, DomainEventRecord> =
                domain_events::Entity::find()
                    .filter(domain_events::Column::Id.is_in(event_ids))
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::from_db_err)?
                    .into_iter()
                    .map(|m| map_event(m).map(|e| (e.id.clone(), e)))
                    .collect::<Result<_>>()?;
            let due: Vec<String> = rows
                .iter()
                .filter(|row| {
                    retention
                        .secs_for(&row.plugin_id, events.get(&row.event_id))
                        .is_some_and(|secs| {
                            let waited_since =
                                parse_dt(&row.created_at).max(parse_dt(&row.run_after));
                            now - waited_since >= Duration::seconds(secs)
                        })
                })
                .map(|row| row.id.clone())
                .collect();
            if !due.is_empty() {
                expired += self
                    .exec_bumped(
                        event_deliveries::Entity::update_many()
                            .col_expr(
                                event_deliveries::Column::State,
                                sea_orm::sea_query::Expr::value(STATE_EXPIRED),
                            )
                            .col_expr(
                                event_deliveries::Column::Outcome,
                                sea_orm::sea_query::Expr::value(Some(STATE_EXPIRED.to_string())),
                            )
                            .col_expr(
                                event_deliveries::Column::ErrorMessage,
                                sea_orm::sea_query::Expr::value(Some(
                                    "not leased within its retention period".to_string(),
                                )),
                            )
                            .col_expr(
                                event_deliveries::Column::UpdatedAt,
                                sea_orm::sea_query::Expr::value(now_s.clone()),
                            )
                            .filter(event_deliveries::Column::Id.is_in(due))
                            .filter(event_deliveries::Column::State.eq(STATE_PENDING))
                            .filter(event_deliveries::Column::AttemptCount.eq(0i64))
                            .filter(event_deliveries::Column::ResumePending.eq(0i64)),
                        LiveTopic::Deliveries,
                        Bump::Always,
                    )
                    .await?;
            }
            if u64::try_from(rows.len()).unwrap_or(u64::MAX) < page {
                after = None;
                break;
            }
            if examined >= max_rows {
                break;
            }
        }
        if let Ok(mut cursor) = self.expire_cursor.lock() {
            *cursor = after;
        }
        Ok(expired)
    }

    /// Reads one page of past domain events for `EventPublisher.read`.
    ///
    /// Scans the outbox in `(created_at, id)` order from `read.start`, never
    /// before `read.retention_days`, and returns the events any of
    /// `read.subscriptions` matches (type, schema version and filter, as
    /// delivery does), limited to `read.account_id` when set. Queue messages
    /// are never returned. One call examines at most
    /// [`EVENT_STREAM_SCAN_FACTOR`] times `read.limit` rows, in pages that fit
    /// the adapter's bind and result-row limits; when the budget runs out
    /// first the page says `more` and its `last_scanned` resumes the scan.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn read_event_stream(&self, read: &EventStreamRead) -> Result<EventStreamPage> {
        let limit = read.limit.max(1);
        let budget = limit.saturating_mul(EVENT_STREAM_SCAN_FACTOR);
        let window = i64::try_from(read.retention_days.saturating_mul(86_400)).unwrap_or(i64::MAX);
        let cutoff = read
            .now
            .checked_sub_signed(Duration::seconds(window))
            .unwrap_or(chrono::DateTime::<Utc>::MIN_UTC);
        let cutoff_s = cutoff.to_rfc3339();
        let settle = i64::try_from(read.settle_secs).unwrap_or(i64::MAX);
        let watermark = read
            .now
            .checked_sub_signed(Duration::seconds(settle))
            .unwrap_or(chrono::DateTime::<Utc>::MIN_UTC)
            .to_rfc3339();
        let (lower, mut after, truncated) = match &read.start {
            EventStreamStart::Oldest => (cutoff_s, None, false),
            EventStreamStart::Since(since) => {
                let truncated = *since < cutoff;
                (since.max(&cutoff).to_rfc3339(), None, truncated)
            }
            EventStreamStart::After { created_at, id } => {
                let truncated = parse_dt(created_at) < cutoff;
                (cutoff_s, Some((created_at.clone(), id.clone())), truncated)
            }
        };
        let mut types: Vec<String> = read
            .subscriptions
            .iter()
            .filter(|sub| !sub.is_queue())
            .map(|sub| sub.event_type.clone())
            .collect();
        types.sort();
        types.dedup();
        let mut page = EventStreamPage {
            truncated,
            ..EventStreamPage::default()
        };
        if types.is_empty() {
            return Ok(page);
        }
        // A type list that does not fit the bind budget is matched in Rust.
        let fixed = EVENT_STREAM_FIXED_BINDS;
        let types_in_sql = u32::try_from(types.len())
            .ok()
            .filter(|n| fixed.saturating_add(*n) < self.max_binds);
        let bind_room = self
            .max_binds
            .saturating_sub(fixed)
            .saturating_sub(types_in_sql.unwrap_or(0));
        // Shrinks for good when a batch overruns the adapter's result-byte
        // budget, so large payloads cost smaller batches, not a failed read.
        let mut chunk = u64::from(bind_room.min(self.max_result_rows).min(64))
            .min(u64::try_from(limit).unwrap_or(u64::MAX))
            .max(1);
        let mut scanned = 0usize;
        loop {
            let mut query = domain_events::Entity::find()
                .filter(domain_events::Column::QueueName.eq(CORE_EVENTS_QUEUE))
                .filter(domain_events::Column::CreatedAt.gte(lower.clone()))
                .filter(domain_events::Column::CreatedAt.lte(watermark.clone()));
            if types_in_sql.is_some() {
                query = query.filter(domain_events::Column::EventType.is_in(types.clone()));
            }
            if let Some(account) = &read.account_id {
                query = query.filter(domain_events::Column::AccountId.eq(account.clone()));
            }
            if let Some((created_at, id)) = &after {
                query = query.filter(
                    Condition::any()
                        .add(domain_events::Column::CreatedAt.gt(created_at.clone()))
                        .add(
                            Condition::all()
                                .add(domain_events::Column::CreatedAt.eq(created_at.clone()))
                                .add(domain_events::Column::Id.gt(id.clone())),
                        ),
                );
            }
            let query = query
                .order_by_asc(domain_events::Column::CreatedAt)
                .order_by_asc(domain_events::Column::Id);
            let (rows, take) = shrink_on_large_result(chunk, |take| {
                let query = query.clone().limit(take);
                async move { query.all(&self.db).await.map_err(LibraryError::from_db_err) }
            })
            .await?;
            chunk = take;
            let fetched = rows.len();
            for row in rows {
                let position = (row.created_at.clone(), row.id.clone());
                let event = map_event(row)?;
                scanned += 1;
                after = Some(position);
                if read
                    .subscriptions
                    .iter()
                    .any(|sub| subscription_matches_event(sub, &event))
                {
                    page.events.push(event);
                }
                if page.events.len() >= limit || scanned >= budget {
                    page.more = true;
                    break;
                }
            }
            if page.more || u64::try_from(fetched).unwrap_or(u64::MAX) < chunk {
                break;
            }
        }
        page.last_scanned = after;
        page.expired_event_ids = self
            .expired_event_ids(&read.plugin_key, &page.events)
            .await?;
        Ok(page)
    }

    /// Ids of `events` whose delivery to `plugin_key` or any of its
    /// instances expired.
    ///
    /// Every read is bounded: instance ids come in keyset pages of
    /// `maxResultRows`, and each delivery query selects distinct event ids
    /// from at most `maxResultRows` events, so several expired subscribers
    /// of one event still count as one row.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn expired_event_ids(
        &self,
        plugin_key: &str,
        events: &[DomainEventRecord],
    ) -> Result<Vec<String>> {
        if plugin_key.is_empty() || events.is_empty() {
            return Ok(Vec::new());
        }
        let mut subscriber_ids = vec![plugin_key.to_string()];
        subscriber_ids.extend(self.plugin_instance_ids(plugin_key).await?);
        let ids: Vec<String> = events.iter().map(|event| event.id.clone()).collect();
        // One bind for the state; the rest split between the two id lists.
        let room = usize::try_from(self.max_binds.saturating_sub(1))
            .unwrap_or(usize::MAX)
            .max(2);
        let subscribers_per = subscriber_ids.len().min(room / 2).max(1);
        let events_per = room
            .saturating_sub(subscribers_per)
            .min(usize::try_from(self.max_result_rows).unwrap_or(usize::MAX))
            .max(1);
        let mut expired = std::collections::BTreeSet::new();
        for subscribers in subscriber_ids.chunks(subscribers_per) {
            for event_chunk in ids.chunks(events_per) {
                let rows: Vec<String> = event_deliveries::Entity::find()
                    .filter(event_deliveries::Column::State.eq(STATE_EXPIRED))
                    .filter(event_deliveries::Column::PluginId.is_in(subscribers.to_vec()))
                    .filter(event_deliveries::Column::EventId.is_in(event_chunk.to_vec()))
                    .distinct()
                    .into_column(event_deliveries::Column::EventId)
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::from_db_err)?;
                expired.extend(rows);
            }
        }
        Ok(ids.into_iter().filter(|id| expired.contains(id)).collect())
    }

    /// Instance ids of `plugin_key`, read in keyset pages of
    /// `maxResultRows` so a plugin with many instances stays within the
    /// adapter's result cap.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn plugin_instance_ids(&self, plugin_key: &str) -> Result<Vec<String>> {
        let page = u64::from(self.max_result_rows.max(1));
        let mut out: Vec<String> = Vec::new();
        loop {
            let mut query = plugin_instances::Entity::find()
                .filter(plugin_instances::Column::PluginKey.eq(plugin_key));
            if let Some(last) = out.last() {
                query = query.filter(plugin_instances::Column::PluginInstanceId.gt(last.clone()));
            }
            let rows: Vec<String> = query
                .order_by_asc(plugin_instances::Column::PluginInstanceId)
                .limit(page)
                .into_column(plugin_instances::Column::PluginInstanceId)
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            let full = u64::try_from(rows.len()).unwrap_or(u64::MAX) >= page;
            out.extend(rows);
            if !full {
                return Ok(out);
            }
        }
    }

    /// Delete terminal deliveries past their retention windows, then empty events.
    ///
    /// Acked, rejected and expired rows use `retention_days`. Dead letters use
    /// `dead_letter_retention_days`. Dispatched parent events with no remaining
    /// deliveries are removed only after the same `retention_days` cutoff.
    /// Expired per-node catalog heartbeats are swept here too. Runs every
    /// [`EventPruneStep`] in order; a caller that must recheck a lease between
    /// deletes runs [`Self::prune_event_step`] itself.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the delete fails.
    pub async fn prune_event_deliveries(
        &self,
        retention_days: u64,
        dead_letter_retention_days: u64,
    ) -> Result<u64> {
        let mut removed = 0;
        for step in EventPruneStep::ALL {
            removed += self
                .prune_event_step(step, retention_days, dead_letter_retention_days)
                .await?;
        }
        Ok(removed)
    }

    /// Clears the payloads of observability asks and answers on node queues
    /// created at or before `cutoff` (RFC 3339) that no delivery can still
    /// run: dispatched, and with no delivery left `pending` or `running`.
    /// One statement checks both, so a message dispatched after the expiry
    /// step (whose new delivery is pending, or already claimed by a worker
    /// that has yet to read the event) keeps its payload until a later
    /// pass, and a message the dispatcher has not reached keeps it too;
    /// none can become a delivery of `{}`.
    ///
    /// # Returns
    ///
    /// How many payloads were cleared.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    #[doc(hidden)]
    pub async fn clear_stale_node_observability_payloads(&self, cutoff: &str) -> Result<u64> {
        exec_host_sql(
            &self.db,
            self.leftover_in_process(),
            "UPDATE domain_events SET payload = '{}' \
             WHERE substr(queue_name, 1, 5) = 'node.' \
             AND substr(dedup_key, 1, 18) = 'observability.hot_' \
             AND created_at <= ? AND dispatch_state = 'dispatched' AND payload <> '{}' \
             AND NOT EXISTS ( \
                SELECT 1 FROM event_deliveries d \
                WHERE d.event_id = domain_events.id AND d.state IN ('pending', 'running') \
             )",
            [cutoff.to_owned().into()],
        )
        .await
    }

    /// Runs one delete of [`Self::prune_event_deliveries`].
    ///
    /// # Arguments
    ///
    /// * `step` - Which rows to expire or delete.
    /// * `retention_days` - Window for acked, rejected and expired
    ///   deliveries and empty dispatched events, and the cap on every
    ///   delivery retention period.
    /// * `dead_letter_retention_days` - Window for dead letters.
    ///
    /// # Returns
    ///
    /// The number of rows expired or removed.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the delete fails.
    pub async fn prune_event_step(
        &self,
        step: EventPruneStep,
        retention_days: u64,
        dead_letter_retention_days: u64,
    ) -> Result<u64> {
        let terminal_cutoff = || {
            (Utc::now() - chrono::Duration::days(i64::try_from(retention_days).unwrap_or(7)))
                .to_rfc3339()
        };
        match step {
            EventPruneStep::StaleNodeObservability => {
                let cutoff = (Utc::now() - Duration::seconds(NODE_OBSERVABILITY_MESSAGE_TTL_SECS))
                    .to_rfc3339();
                // Node messages carry no event type, so the dedup key (which
                // names the message kind first) picks them out; `substr`
                // with literal bounds stays inside the contract on every
                // engine, where a `LIKE` pattern this long would not.
                let stale = "substr(queue_name, 1, 5) = 'node.' \
                     AND substr(dedup_key, 1, 18) = 'observability.hot_' \
                     AND created_at <= ?";
                let expire_sql = format!(
                    "UPDATE event_deliveries SET state = 'expired', updated_at = ? \
                     WHERE state = 'pending' AND event_id IN ( \
                        SELECT id FROM domain_events WHERE {stale} \
                     )"
                );
                let now = now_str();
                let expire = crate::store_support::batch::exec(
                    &expire_sql,
                    vec![
                        crate::store_support::batch::text(&now),
                        crate::store_support::batch::text(&cutoff),
                    ],
                );
                // The expiry and the counter bump commit as one batch; the
                // bump only moves when a delivery carries this sweep's
                // stamp, so an empty sweep notifies no one.
                let expired = if self.admits_statement(&expire) {
                    let reply = self
                        .execute_host_batch(crate::store_support::batch::request(
                            &format!("event-prune.stale-node:{}", Uuid::new_v4()),
                            vec![expire, bump_if_stamped(LiveTopic::Deliveries, &now)?],
                        ))
                        .await?;
                    crate::store_support::batch::rows_affected(&reply, 0)
                } else {
                    let expired = exec_host_sql(
                        &self.db,
                        self.leftover_in_process(),
                        &expire_sql,
                        [now.clone().into(), cutoff.clone().into()],
                    )
                    .await?;
                    if expired > 0 {
                        self.bump_after_oversized_write(LiveTopic::Deliveries).await;
                    }
                    expired
                };
                let cleared = self
                    .clear_stale_node_observability_payloads(&cutoff)
                    .await?;
                Ok(expired + cleared)
            }
            EventPruneStep::ExpireUnleased => {
                self.expire_unleased_event_deliveries(retention_days, Utc::now())
                    .await
            }
            EventPruneStep::TerminalDeliveries => {
                let cutoff = terminal_cutoff();
                let terminal = || {
                    Condition::all()
                        .add(event_deliveries::Column::State.is_in([
                            STATE_ACKED,
                            STATE_REJECTED,
                            STATE_EXPIRED,
                        ]))
                        .add(event_deliveries::Column::UpdatedAt.lte(cutoff.clone()))
                };
                let probe = event_deliveries::Entity::find().filter(terminal());
                self.exec_bumped(
                    event_deliveries::Entity::delete_many().filter(terminal()),
                    LiveTopic::Deliveries,
                    Bump::IfAny(sea_probe(&probe)?),
                )
                .await
            }
            EventPruneStep::DeadLetters => {
                let dead_letter_cutoff = (Utc::now()
                    - chrono::Duration::days(
                        i64::try_from(dead_letter_retention_days).unwrap_or(30),
                    ))
                .to_rfc3339();
                let dead = || {
                    Condition::all()
                        .add(event_deliveries::Column::State.eq(STATE_DEAD_LETTER))
                        .add(event_deliveries::Column::UpdatedAt.lte(dead_letter_cutoff.clone()))
                };
                let probe = event_deliveries::Entity::find().filter(dead());
                self.exec_bumped(
                    event_deliveries::Entity::delete_many().filter(dead()),
                    LiveTopic::Deliveries,
                    Bump::IfAny(sea_probe(&probe)?),
                )
                .await
            }
            EventPruneStep::StaleSubscriberNodes => {
                let heartbeat_cutoff = (Utc::now()
                    - Duration::seconds(EVENT_SUBSCRIBER_HEARTBEAT_TTL_SECS))
                .to_rfc3339();
                Ok(event_subscriber_nodes::Entity::delete_many()
                    .filter(event_subscriber_nodes::Column::HeartbeatAt.lt(heartbeat_cutoff))
                    .exec(&self.db)
                    .await
                    .map_err(LibraryError::Orm)?
                    .rows_affected)
            }
            EventPruneStep::EmptyEvents => {
                exec_host_sql(
                    &self.db,
                    self.leftover_in_process(),
                    "DELETE FROM domain_events WHERE dispatch_state = 'dispatched' \
                     AND created_at <= ? AND NOT EXISTS ( \
                        SELECT 1 FROM event_deliveries d WHERE d.event_id = domain_events.id \
                     )",
                    [terminal_cutoff().into()],
                )
                .await
            }
        }
    }
}

/// How long an observability ask or answer between nodes keeps its
/// payload: well past the 8 s a query waits for answers and the minute of
/// clock slack an ask is still answered within.
pub const NODE_OBSERVABILITY_MESSAGE_TTL_SECS: i64 = 600;

/// One delete of [`LibraryStore::prune_event_deliveries`], in run order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventPruneStep {
    /// Observability asks and answers on node queues older than ten
    /// minutes (`NODE_OBSERVABILITY_MESSAGE_TTL_SECS`): deliveries still pending
    /// become `expired` (a node that stopped never consumes them) and the
    /// payloads, records included, are cleared (a node that stopped after
    /// its ack never cleared them). The rows themselves keep the usual
    /// retention.
    StaleNodeObservability,
    /// Pending deliveries never leased within their retention period become
    /// `expired` (see [`LibraryStore::expire_unleased_event_deliveries`]).
    ExpireUnleased,
    /// Acked, rejected and expired deliveries past `retention_days`.
    TerminalDeliveries,
    /// Dead letters past `dead_letter_retention_days`.
    DeadLetters,
    /// Per-node subscriber heartbeats past their TTL.
    StaleSubscriberNodes,
    /// Dispatched events past `retention_days` with no deliveries left.
    EmptyEvents,
}

impl EventPruneStep {
    /// Every step, in the order the deletes must run (deliveries before the
    /// events they belong to).
    pub const ALL: [Self; 6] = [
        Self::StaleNodeObservability,
        Self::ExpireUnleased,
        Self::TerminalDeliveries,
        Self::DeadLetters,
        Self::StaleSubscriberNodes,
        Self::EmptyEvents,
    ];
}

/// Deliveries one expiry page reads.
///
/// # Arguments
///
/// * `max_binds` - The adapter's bind limit; the expiry `UPDATE` binds one
///   id per delivery plus [`EXPIRE_FIXED_BINDS`].
/// * `max_result_rows` - The adapter's result-row limit, which bounds both
///   the candidate read and the parent-event read (one event per delivery).
/// * `max_rows` - The caller's scan budget.
///
/// # Returns
///
/// The smallest of those bounds and 64, and at least one.
#[doc(hidden)]
pub fn expire_page_size(max_binds: u32, max_result_rows: u32, max_rows: usize) -> u64 {
    u64::from(
        max_binds
            .saturating_sub(EXPIRE_FIXED_BINDS)
            .min(max_result_rows)
            .min(64),
    )
    .min(u64::try_from(max_rows).unwrap_or(u64::MAX))
    .max(1)
}

/// Retention periods of the live subscriber catalog, by subscriber.
struct DeliveryRetention<'a> {
    /// Live subscriptions keyed by subscriber `plugin_id`.
    by_plugin: std::collections::HashMap<&'a str, &'a [EventCatalogSubscription]>,
    /// The events retention window in seconds; no delivery retention exceeds it.
    cap_secs: i64,
}

impl<'a> DeliveryRetention<'a> {
    /// Index `catalog` by subscriber, capping every period at `cap_secs`.
    fn new(catalog: &'a [EventSubscriberCatalogRecord], cap_secs: i64) -> Self {
        Self {
            by_plugin: catalog
                .iter()
                .map(|row| (row.plugin_id.as_str(), row.subscriptions.as_slice()))
                .collect(),
            cap_secs: cap_secs.max(1),
        }
    }

    /// The shortest retention any delivery can have, in seconds: the
    /// smallest declared period, the default, and the cap.
    fn shortest_secs(&self) -> i64 {
        self.by_plugin
            .values()
            .flat_map(|subs| subs.iter())
            .filter_map(|sub| sub.message_retention_secs)
            .chain(std::iter::once(EVENT_DELIVERY_DEFAULT_RETENTION_SECS))
            .map(i64::from)
            .min()
            .unwrap_or(i64::from(EVENT_DELIVERY_DEFAULT_RETENTION_SECS))
            .min(self.cap_secs)
            .max(1)
    }

    /// Retention in seconds for one delivery, or `None` when it never expires.
    ///
    /// # Arguments
    ///
    /// * `plugin_id` - The delivery's subscriber.
    /// * `event` - The parent event; `None` when it could not be read.
    ///
    /// # Returns
    ///
    /// `None` for host and node consumers. A subscriber with no live
    /// catalog row (every node running it stopped heartbeating) gets the
    /// events retention window, so a declared period is never cut short by a
    /// node outage. Otherwise the period of the subscriber's first live
    /// subscription that matches `event` in full
    /// ([`subscription_matches_event`], as dispatch picks it), or the default
    /// when no subscription matches or the match declares none; capped at the
    /// events retention window.
    fn secs_for(&self, plugin_id: &str, event: Option<&DomainEventRecord>) -> Option<i64> {
        if plugin_id.starts_with(HOST_CONSUMER_PREFIX)
            || crate::store_support::node_queue::is_node_consumer_id(plugin_id)
        {
            return None;
        }
        let Some(subs) = self.by_plugin.get(plugin_id) else {
            return Some(self.cap_secs);
        };
        let declared = Some(subs)
            .zip(event)
            .and_then(|(subs, event)| {
                subs.iter()
                    .find(|sub| subscription_matches_event(sub, event))
            })
            .and_then(|sub| sub.message_retention_secs);
        Some(
            i64::from(declared.unwrap_or(EVENT_DELIVERY_DEFAULT_RETENTION_SECS))
                .min(self.cap_secs)
                .max(1),
        )
    }
}

/// Mint an event id when empty and reject oversized or blank publish fields.
///
/// # Errors
///
/// Returns [`LibraryError::Other`] when the payload exceeds 64 KiB, when
/// `dedup_key` is blank, when a domain event (bus row) has no `event_type`
/// or a queue message has one, when the queue name or content type is not
/// recognised, or when `source` is not empty and fails the source grammar.
pub fn prepare_publish_domain_event(
    mut spec: PublishDomainEventSpec,
) -> Result<PublishDomainEventSpec> {
    const MAX_PAYLOAD: usize = 65_536;
    if spec.payload.len() > MAX_PAYLOAD {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "domain event payload of {} bytes exceeds {MAX_PAYLOAD}",
            spec.payload.len()
        )));
    }
    spec.queue_name = queue_name_or_bus(&spec.queue_name).to_string();
    if !is_valid_queue_name(&spec.queue_name) {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "queue name `{}` must be `[a-z0-9][a-z0-9._-]*` and at most 63 chars",
            spec.queue_name
        )));
    }
    spec.content_type = if spec.content_type.trim().is_empty() {
        QUEUE_CONTENT_TYPE_JSON.to_string()
    } else {
        spec.content_type.trim().to_string()
    };
    if !matches!(
        spec.content_type.as_str(),
        QUEUE_CONTENT_TYPE_JSON | QUEUE_CONTENT_TYPE_TEXT | QUEUE_CONTENT_TYPE_BYTES
    ) {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "queue message content type `{}` must be json, text, or bytes",
            spec.content_type
        )));
    }
    if spec.dedup_key.trim().is_empty() {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "domain event dedup_key is required"
        )));
    }
    if spec.queue_name == CORE_EVENTS_QUEUE {
        if spec.event_type.trim().is_empty() {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "domain event type is required on the event bus"
            )));
        }
        if spec.content_type != QUEUE_CONTENT_TYPE_JSON {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "domain events on the event bus must be JSON"
            )));
        }
    } else if !spec.event_type.trim().is_empty() {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "queue message on `{}` must not carry an event type",
            spec.queue_name
        )));
    }
    validate_event_source(&spec.source)?;
    if spec.id.trim().is_empty() {
        spec.id = Uuid::new_v4().to_string();
    } else {
        spec.id = spec.id.trim().to_string();
        // `EVENTS.read` cursors name rows by id; an id a cursor cannot
        // carry would stop every read at that row.
        if !bookclerk_plugin_abi::is_cursor_event_id(&spec.id) {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "event id must be at most {} bytes with no whitespace or control characters",
                bookclerk_plugin_abi::MAX_CURSOR_EVENT_ID_BYTES
            )));
        }
    }
    Ok(spec)
}

/// What an acquire event says about the title it reports, beside the
/// edition it names.
///
/// Events never name the holding that acquired the edition, because the
/// edition is what consumers act on. They still name the store account
/// (`accountId`).
#[derive(Debug, Clone, Copy)]
#[doc(hidden)]
pub struct AcquireEventTitle<'a> {
    /// The store's source label (`audible`, `libro`, ...).
    pub source: &'a str,
    /// The title's ASIN, when the store has one.
    pub asin: Option<&'a str>,
    /// The title's ISBN, when the store has one.
    pub isbn: Option<&'a str>,
    /// The store account that holds the title.
    pub account_id: &'a str,
    /// The primary audio key already recorded, used when a write names
    /// none.
    pub storage_key: Option<&'a str>,
}

impl<'a> AcquireEventTitle<'a> {
    /// The event view of `title` (the library model's account title).
    #[doc(hidden)]
    pub fn of_title(title: &'a crate::AcquireTitle) -> Self {
        Self {
            source: &title.source,
            asin: title.asin.as_deref(),
            isbn: title.isbn.as_deref(),
            account_id: &title.account_id,
            storage_key: title.storage_key.as_deref(),
        }
    }
}

/// Build the `book_acquired` outbox spec for a title.
///
/// `edition_id` is the title's edition: `editionId` in the payload, and the
/// event's correlation and ordering key.
///
/// The spec's dedup key is only the prefix `book_acquired:{edition id}:`.
/// The batch that inserts the event appends the edition's announce round to
/// it in SQL, under the edition row's lock ([`super::acquire_state_sql::ANNOUNCED_KEY`]), so a
/// write that only repeats an acquire already announced inserts nothing,
/// while an acquire after a reset, a queue or a failure (each of which
/// starts a new round) publishes again.
#[doc(hidden)]
pub fn book_acquired_spec(
    title: AcquireEventTitle<'_>,
    storage_key: Option<&str>,
    edition_id: &str,
) -> PublishDomainEventSpec {
    let key = storage_key.or(title.storage_key).unwrap_or_default();
    let path_keys = if key.is_empty() {
        Vec::<String>::new()
    } else {
        vec![key.to_string()]
    };
    let payload = serde_json::json!({
        "editionId": edition_id,
        "source": title.source,
        "asin": title.asin,
        "isbn": title.isbn,
        "pathKeys": path_keys,
        "accountId": title.account_id,
    });
    PublishDomainEventSpec {
        id: String::new(),
        event_type: crate::BOOK_ACQUIRED.into(),
        schema_version: 1,
        account_id: title.account_id.to_string(),
        source: title.source.to_string(),
        correlation_id: edition_id.to_string(),
        causation_id: String::new(),
        dedup_key: book_acquired_key_prefix(edition_id),
        payload: serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into()),
        ordering_key: edition_id.to_string(),
        ..PublishDomainEventSpec::default()
    }
}

/// The dedup key prefix every `book_acquired` naming edition `edition_id`
/// shares.
fn book_acquired_key_prefix(edition_id: &str) -> String {
    format!("book_acquired:{edition_id}:")
}

/// Longest `reason` a `book_acquire_failed` event carries, in bytes.
const MAX_FAILURE_REASON_BYTES: usize = 1024;

/// Build the outbox spec of a book's change to `status`, any acquire state
/// but acquired (which [`book_acquired_spec`] announces).
///
/// Every change gets its own dedup key, since a book can pass through the
/// same state many times. A failure also says why, with secrets redacted.
fn acquire_change_spec(
    title: AcquireEventTitle<'_>,
    edition_id: &str,
    status: AcquireStatus,
    error_message: Option<&str>,
) -> PublishDomainEventSpec {
    let event_type = crate::acquire_event_type(status);
    let mut payload = serde_json::json!({
        "editionId": edition_id,
        "source": title.source,
        "asin": title.asin,
        "isbn": title.isbn,
        "accountId": title.account_id,
    });
    if status == AcquireStatus::Error {
        let reason = error_message.map(|message| {
            let mut reason = bookclerk_config::redact_str(message);
            if reason.len() > MAX_FAILURE_REASON_BYTES {
                let end = (0..=MAX_FAILURE_REASON_BYTES)
                    .rev()
                    .find(|at| reason.is_char_boundary(*at))
                    .unwrap_or(0);
                reason.truncate(end);
            }
            reason
        });
        payload["reason"] = reason.into();
    }
    PublishDomainEventSpec {
        id: String::new(),
        event_type: event_type.into(),
        schema_version: 1,
        account_id: title.account_id.to_string(),
        source: title.source.to_string(),
        correlation_id: edition_id.to_string(),
        causation_id: String::new(),
        dedup_key: format!("{event_type}:{edition_id}:{}", Uuid::new_v4()),
        payload: payload.to_string(),
        ordering_key: edition_id.to_string(),
        ..PublishDomainEventSpec::default()
    }
}

/// The outbox row an acquire state change of `title`'s edition
/// `edition_id` publishes: the event [`crate::acquire_event_type`] names
/// for `status`.
///
/// # Errors
///
/// Returns an error when the spec fails [`prepare_publish_domain_event`].
#[doc(hidden)]
pub fn acquire_status_event(
    title: AcquireEventTitle<'_>,
    edition_id: &str,
    status: AcquireStatus,
    storage_key: Option<&str>,
    error_message: Option<&str>,
) -> Result<PublishDomainEventSpec> {
    let spec = match status {
        AcquireStatus::Acquired => book_acquired_spec(title, storage_key, edition_id),
        AcquireStatus::NotAcquired
        | AcquireStatus::Queued
        | AcquireStatus::Downloading
        | AcquireStatus::Error => acquire_change_spec(title, edition_id, status, error_message),
    };
    prepare_publish_domain_event(spec)
}

/// One acquire state write, keyed by the account holding that made it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AcquireStatusWrite<'a> {
    /// The edition the holding's listing sells, and the holding.
    pub(crate) holding: &'a TitleHolding,
    /// The title the event reports.
    pub(crate) title: AcquireEventTitle<'a>,
    /// The new state.
    pub(crate) status: AcquireStatus,
    /// Object-storage key for the primary audio artifact.
    pub(crate) storage_key: Option<&'a str>,
    /// Failure message to persist, if any.
    pub(crate) error_message: Option<&'a str>,
}

/// Insert an outbox row or return the existing id for the same namespaced key.
pub(crate) async fn publish_domain_event_on<C: ConnectionTrait>(
    db: &C,
    spec: PublishDomainEventSpec,
) -> Result<PublishDomainEventOutcome> {
    let spec = prepare_publish_domain_event(spec)?;
    if let Some(existing) = domain_events::Entity::find()
        .filter(domain_events::Column::QueueName.eq(&spec.queue_name))
        .filter(domain_events::Column::AccountId.eq(&spec.account_id))
        .filter(domain_events::Column::Source.eq(&spec.source))
        .filter(domain_events::Column::EventType.eq(&spec.event_type))
        .filter(domain_events::Column::DedupKey.eq(&spec.dedup_key))
        .one(db)
        .await
        .map_err(LibraryError::Orm)?
    {
        return Ok(PublishDomainEventOutcome::Duplicate {
            existing_id: existing.id,
        });
    }
    let now = now_str();
    let deliver_after = deliver_after_for(&spec, &now);
    let id = spec.id;
    let event_type = spec.event_type.clone();
    let dedup_key = spec.dedup_key.clone();
    let account_id = spec.account_id.clone();
    let source = spec.source.clone();
    let queue_name = spec.queue_name.clone();
    let model = domain_events::ActiveModel {
        id: Set(id.clone()),
        event_type: Set(spec.event_type),
        schema_version: Set(spec.schema_version.max(1)),
        occurred_at: Set(now.clone()),
        account_id: Set(spec.account_id),
        source: Set(spec.source),
        correlation_id: Set(spec.correlation_id),
        causation_id: Set(spec.causation_id),
        dedup_key: Set(spec.dedup_key),
        payload: Set(spec.payload),
        ordering_key: Set(spec.ordering_key),
        dispatch_state: Set(STATE_PENDING.into()),
        created_at: Set(now),
        wake_pending: Set(1),
        wake_lease_owner: NotSet,
        wake_lease_expires_at: NotSet,
        wake_cursor_at: Set(String::new()),
        wake_cursor_id: Set(String::new()),
        dispatch_snapshot_json: Set(String::new()),
        queue_name: Set(spec.queue_name),
        content_type: Set(spec.content_type),
        deliver_after: Set(deliver_after),
        trace_parent: Set(current_trace_parent()),
    };
    match model.insert(db).await {
        Ok(_) => Ok(PublishDomainEventOutcome::Created { id }),
        Err(err) if is_unique_violation(&err) => {
            if let Some(existing) = domain_events::Entity::find()
                .filter(domain_events::Column::QueueName.eq(queue_name))
                .filter(domain_events::Column::AccountId.eq(account_id))
                .filter(domain_events::Column::Source.eq(source))
                .filter(domain_events::Column::EventType.eq(event_type))
                .filter(domain_events::Column::DedupKey.eq(dedup_key))
                .one(db)
                .await
                .map_err(LibraryError::Orm)?
            {
                return Ok(PublishDomainEventOutcome::Duplicate {
                    existing_id: existing.id,
                });
            }
            Err(LibraryError::Orm(err))
        }
        Err(err) => Err(LibraryError::Orm(err)),
    }
}

/// The live subscriptions of `plugins`, by plugin: the union over the enabled
/// rows whose heartbeat is current. A plugin no live node registers has no
/// entry; one that live nodes only disable has an empty one.
///
/// # Arguments
///
/// * `db` - Where to read.
/// * `plugins` - Subscriber ids, as on the deliveries.
/// * `page` - Most rows one read returns.
/// * `in_chunk` - Most ids one statement binds.
///
/// # Errors
///
/// Returns [`LibraryError::Orm`] when a read fails.
async fn live_subscriptions_on<C: ConnectionTrait>(
    db: &C,
    plugins: &std::collections::BTreeSet<String>,
    page: u64,
    in_chunk: usize,
) -> Result<std::collections::HashMap<String, Vec<EventCatalogSubscription>>> {
    let page = page.max(1);
    let cutoff = (Utc::now() - Duration::seconds(EVENT_SUBSCRIBER_HEARTBEAT_TTL_SECS)).to_rfc3339();
    let plugins: Vec<String> = plugins.iter().cloned().collect();
    let mut nodes = Vec::new();
    // Five binds go to the heartbeat, the keyset and the page.
    for chunk in plugins.chunks(in_chunk.saturating_sub(5).max(1)) {
        let mut after: Option<(String, String)> = None;
        loop {
            let mut query = event_subscriber_nodes::Entity::find()
                .filter(event_subscriber_nodes::Column::HeartbeatAt.gte(cutoff.clone()))
                .filter(event_subscriber_nodes::Column::PluginId.is_in(chunk.to_vec()));
            if let Some((plugin_id, node_id)) = &after {
                query = query.filter(
                    Condition::any()
                        .add(event_subscriber_nodes::Column::PluginId.gt(plugin_id.clone()))
                        .add(
                            Condition::all()
                                .add(event_subscriber_nodes::Column::PluginId.eq(plugin_id.clone()))
                                .add(event_subscriber_nodes::Column::NodeId.gt(node_id.clone())),
                        ),
                );
            }
            let rows = query
                .order_by_asc(event_subscriber_nodes::Column::PluginId)
                .order_by_asc(event_subscriber_nodes::Column::NodeId)
                .limit(page)
                .all(db)
                .await
                .map_err(LibraryError::Orm)?;
            let full = u64::try_from(rows.len()).unwrap_or(u64::MAX) >= page;
            after = rows
                .last()
                .map(|row| (row.plugin_id.clone(), row.node_id.clone()));
            for row in rows {
                nodes.push(map_node_row(row)?);
            }
            if !full || after.is_none() {
                break;
            }
        }
    }
    Ok(collapse_live_subscriber_nodes(&nodes)
        .into_iter()
        .map(|record| (record.plugin_id, record.subscriptions))
        .collect())
}

/// Process one delivery page for a claimed `wake_pending` event, then persist cursor.
///
/// A delivery wakes only under what its plugin may see now
/// ([`event_may_wake`]), so a scope refused while it slept no longer tells it
/// anything.
///
/// Cursor release and finish require `wake_lease_owner = owner` and `wake_pending = 1`.
/// Zero rows affected is fence loss: do not overwrite another owner’s cursor.
async fn wake_one_page_on<C>(
    db: &C,
    store: Option<&LibraryStore>,
    in_process: bool,
    row: &domain_events::Model,
    owner: &str,
    page: u64,
    max_binds: usize,
) -> Result<u32>
where
    C: ConnectionTrait + StreamTrait,
{
    let event = map_event(row.clone())?;
    if event.event_type.trim().is_empty() {
        let _ = finish_wake_on(db, &event.id, owner).await?;
        return Ok(0);
    }
    let now = now_str();
    let mut cursor_at = row.wake_cursor_at.clone();
    let mut cursor_id = row.wake_cursor_id.clone();
    let rows = event_deliveries::Entity::find()
        .filter(event_deliveries::Column::State.eq(STATE_PENDING))
        .filter(event_deliveries::Column::WakeEventType.eq(&event.event_type))
        .filter(event_deliveries::Column::EventId.ne(&event.id))
        .filter(
            Condition::any()
                .add(event_deliveries::Column::CreatedAt.gt(cursor_at.clone()))
                .add(
                    Condition::all()
                        .add(event_deliveries::Column::CreatedAt.eq(cursor_at.clone()))
                        .add(event_deliveries::Column::Id.gt(cursor_id.clone())),
                ),
        )
        .order_by_asc(event_deliveries::Column::CreatedAt)
        .order_by_asc(event_deliveries::Column::Id)
        .limit(page)
        .all(db)
        .await
        .map_err(LibraryError::Orm)?;
    if rows.is_empty() {
        let _ = finish_wake_on(db, &event.id, owner).await?;
        return Ok(0);
    }
    let page_len = rows.len();
    let parent_ids: Vec<String> = rows
        .iter()
        .map(|delivery| delivery.event_id.clone())
        .collect();
    let mut account_by_id = std::collections::HashMap::<String, String>::new();
    let in_chunk = max_binds.max(1);
    for chunk in parent_ids.chunks(in_chunk) {
        let parents = domain_events::Entity::find()
            .filter(domain_events::Column::Id.is_in(chunk.to_vec()))
            .all(db)
            .await
            .map_err(LibraryError::Orm)?;
        for parent in parents {
            account_by_id.insert(parent.id, parent.account_id);
        }
    }
    let subscribers: std::collections::BTreeSet<String> =
        rows.iter().map(|row| row.plugin_id.clone()).collect();
    let live = live_subscriptions_on(db, &subscribers, page, in_chunk).await?;
    let mut ids = Vec::new();
    for delivery in rows {
        cursor_at.clone_from(&delivery.created_at);
        cursor_id.clone_from(&delivery.id);
        if account_by_id.get(&delivery.event_id).map(String::as_str)
            != Some(event.account_id.as_str())
        {
            continue;
        }
        if event_may_wake(
            &delivery.wake_grants_json,
            &delivery.wake_filter_json,
            &event.facts(),
            live.get(&delivery.plugin_id).map(Vec::as_slice),
        ) {
            ids.push(delivery.id);
        }
    }
    let woken = wake_deliveries_fenced_on(
        db, store, in_process, &event.id, owner, &ids, &now, max_binds,
    )
    .await?;
    if u64::try_from(page_len).unwrap_or(page) < page {
        let _ = finish_wake_on(db, &event.id, owner).await?;
    } else {
        let _ = release_wake_cursor_on(db, &event.id, owner, &cursor_at, &cursor_id).await?;
    }
    Ok(woken)
}

/// Persist the next-page cursor and drop the wake lease when this token still owns it.
#[doc(hidden)]
pub async fn release_wake_cursor_on<C: ConnectionTrait>(
    db: &C,
    event_id: &str,
    owner: &str,
    cursor_at: &str,
    cursor_id: &str,
) -> Result<bool> {
    let res = domain_events::Entity::update_many()
        .col_expr(
            domain_events::Column::WakeCursorAt,
            sea_orm::sea_query::Expr::value(cursor_at.to_string()),
        )
        .col_expr(
            domain_events::Column::WakeCursorId,
            sea_orm::sea_query::Expr::value(cursor_id.to_string()),
        )
        .col_expr(
            domain_events::Column::WakeLeaseOwner,
            sea_orm::sea_query::Expr::value(Option::<String>::None),
        )
        .col_expr(
            domain_events::Column::WakeLeaseExpiresAt,
            sea_orm::sea_query::Expr::value(Option::<String>::None),
        )
        .filter(domain_events::Column::Id.eq(event_id))
        .filter(domain_events::Column::WakePending.eq(1i64))
        .filter(domain_events::Column::WakeLeaseOwner.eq(owner))
        .exec(db)
        .await
        .map_err(LibraryError::Orm)?;
    Ok(res.rows_affected == 1)
}

/// Clear `wake_pending` when `owner` still holds the claim token.
#[doc(hidden)]
pub async fn finish_wake_on<C: ConnectionTrait>(
    db: &C,
    event_id: &str,
    owner: &str,
) -> Result<bool> {
    let res = domain_events::Entity::update_many()
        .col_expr(
            domain_events::Column::WakePending,
            sea_orm::sea_query::Expr::value(0i64),
        )
        .col_expr(
            domain_events::Column::WakeLeaseOwner,
            sea_orm::sea_query::Expr::value(Option::<String>::None),
        )
        .col_expr(
            domain_events::Column::WakeLeaseExpiresAt,
            sea_orm::sea_query::Expr::value(Option::<String>::None),
        )
        .col_expr(
            domain_events::Column::WakeCursorAt,
            sea_orm::sea_query::Expr::value(String::new()),
        )
        .col_expr(
            domain_events::Column::WakeCursorId,
            sea_orm::sea_query::Expr::value(String::new()),
        )
        .filter(domain_events::Column::Id.eq(event_id))
        .filter(domain_events::Column::WakePending.eq(1i64))
        .filter(domain_events::Column::WakeLeaseOwner.eq(owner))
        .exec(db)
        .await
        .map_err(LibraryError::Orm)?;
    Ok(res.rows_affected == 1)
}

/// Create deliveries for `subscribers` and mark the event dispatched.
pub(crate) async fn dispatch_event_deliveries_on<C>(
    db: &C,
    in_process: bool,
    event_id: &str,
    subscribers: &[EventSubscriber],
) -> Result<u32>
where
    C: ConnectionTrait + StreamTrait,
{
    let Some(event) = domain_events::Entity::find_by_id(event_id)
        .one(db)
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(0);
    };
    let now = now_str();
    let first_dispatch = event.dispatch_state == STATE_PENDING;
    let created_at = parse_dt(&event.created_at);
    let run_after = if event.deliver_after.is_empty() || event.deliver_after <= now {
        now.clone()
    } else {
        event.deliver_after.clone()
    };
    let mut created = 0u32;
    for sub in subscribers {
        if sub.plugin_id.trim().is_empty() {
            continue;
        }
        let resource_class = if sub.resource_class.trim().is_empty() {
            EVENT_RESOURCE_CLASS_NETWORK
        } else {
            sub.resource_class.trim()
        };
        if resource_class != EVENT_RESOURCE_CLASS_NETWORK {
            continue;
        }
        let delivery_id = format!("{event_id}:{}", sub.plugin_id);
        let idempotency_key = delivery_id.clone();
        let model = event_deliveries::ActiveModel {
            id: Set(delivery_id),
            event_id: Set(event_id.to_string()),
            plugin_id: Set(sub.plugin_id.clone()),
            idempotency_key: Set(idempotency_key),
            state: Set(STATE_PENDING.into()),
            attempt_count: Set(0),
            max_attempts: Set(sub.max_attempts_or_default()),
            lease_owner: NotSet,
            lease_expires_at: NotSet,
            lease_generation: Set(0),
            run_after: Set(run_after.clone()),
            invocation_sequence: Set(0),
            resume_pending: Set(0),
            checkpoint_json: NotSet,
            checkpoint_schema_version: Set(0),
            ordering_key: Set(event.ordering_key.clone()),
            outcome: NotSet,
            error_message: NotSet,
            created_at: Set(now.clone()),
            updated_at: Set(now.clone()),
            cancel_requested: Set(0),
            resource_class: Set(EVENT_RESOURCE_CLASS_NETWORK.into()),
            wake_event_type: Set(String::new()),
            wake_filter_json: Set(String::new()),
            wake_grants_json: Set(String::new()),
            queue_name: Set(event.queue_name.clone()),
            trace_parent: Set(event.trace_parent.clone()),
        };
        match model.insert(db).await {
            Ok(_) => created += 1,
            Err(err) if is_unique_violation(&err) => {}
            Err(err) => return Err(LibraryError::Orm(err)),
        }
    }
    let dispatched = domain_events::Entity::update_many()
        .col_expr(
            domain_events::Column::DispatchState,
            sea_orm::sea_query::Expr::value(STATE_DISPATCHED),
        )
        .filter(domain_events::Column::Id.eq(event_id))
        .filter(domain_events::Column::DispatchState.eq(STATE_PENDING))
        .exec(db)
        .await
        .map_err(LibraryError::Orm)?;
    if first_dispatch && dispatched.rows_affected == 1 {
        let ms = (Utc::now() - created_at).num_milliseconds().max(0);
        bump_event_stats(db, in_process, 0, 0, 0, Some(ms), None).await?;
    }
    if created > 0 {
        // Inside the caller's local transaction, so it commits with the rows.
        bump_on(db, LiveTopic::Deliveries).await?;
    }
    Ok(created)
}

/// Claim the next ready delivery, skipping blocked FIFO keys.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn lease_next_event_delivery_on<C>(
    db: &C,
    in_process: bool,
    owner: &str,
    lease_secs: u64,
    plugin_ids: &[String],
    max_in_flight: u32,
    node_id: &str,
    due_by: chrono::DateTime<Utc>,
) -> Result<Option<EventDeliveryRecord>>
where
    C: ConnectionTrait + StreamTrait,
{
    if plugin_ids.is_empty() {
        return Ok(None);
    }
    let page = claim_page_size();
    let now = Utc::now();
    let now_s = now.to_rfc3339();
    let due_s = due_by.min(now).to_rfc3339();
    sanitize_unknown_event_resource_class_on(db, None, &now_s).await?;
    let lease_expires =
        (now + Duration::seconds(i64::try_from(lease_secs).unwrap_or(60))).to_rfc3339();
    let mut catalog = NodeCatalog::default();
    let mut cursor: Option<(String, String)> = None;
    loop {
        let mut query = event_deliveries::Entity::find()
            .filter(event_deliveries::Column::State.eq(STATE_PENDING))
            .filter(event_deliveries::Column::RunAfter.lte(due_s.clone()))
            .filter(event_deliveries::Column::PluginId.is_in(plugin_ids.to_vec()))
            .filter(event_deliveries::Column::ResourceClass.eq(EVENT_RESOURCE_CLASS_NETWORK));
        if let Some((created_at, id)) = &cursor {
            query = query.filter(claim_keyset_after(created_at, id));
        }
        let candidates = query
            .order_by_asc(event_deliveries::Column::CreatedAt)
            .order_by_asc(event_deliveries::Column::Id)
            .limit(page)
            .all(db)
            .await
            .map_err(LibraryError::Orm)?;
        if candidates.is_empty() {
            return Ok(None);
        }
        cursor = candidates
            .last()
            .map(|m| (m.created_at.clone(), m.id.clone()));
        let barriers = FifoBarriers::read(db, &candidates, None).await?;
        for model in candidates {
            if barriers.blocks(&model) {
                continue;
            }
            if !node_id.trim().is_empty()
                && !delivery_matches_catalog(db, &mut catalog, node_id, &model).await?
            {
                continue;
            }
            lock_plugin_in_flight(db, in_process, &model.plugin_id, &model.resource_class).await?;
            if plugin_in_flight_at_cap(db, &model.plugin_id, &model.resource_class, max_in_flight)
                .await?
            {
                continue;
            }
            let resuming = model.resume_pending != 0;
            let attempt = if resuming {
                model.attempt_count.max(1)
            } else {
                model.attempt_count + 1
            };
            let generation = model.lease_generation + 1;
            let mut update = event_deliveries::Entity::update_many()
                .col_expr(
                    event_deliveries::Column::State,
                    sea_orm::sea_query::Expr::value(STATE_RUNNING),
                )
                .col_expr(
                    event_deliveries::Column::AttemptCount,
                    sea_orm::sea_query::Expr::value(attempt),
                )
                .col_expr(
                    event_deliveries::Column::LeaseOwner,
                    sea_orm::sea_query::Expr::value(Some(owner.to_string())),
                )
                .col_expr(
                    event_deliveries::Column::LeaseExpiresAt,
                    sea_orm::sea_query::Expr::value(Some(lease_expires.clone())),
                )
                .col_expr(
                    event_deliveries::Column::LeaseGeneration,
                    sea_orm::sea_query::Expr::value(generation),
                )
                .col_expr(
                    event_deliveries::Column::UpdatedAt,
                    sea_orm::sea_query::Expr::value(now_s.clone()),
                );
            if resuming {
                update = update.col_expr(
                    event_deliveries::Column::ResumePending,
                    sea_orm::sea_query::Expr::value(0i64),
                );
            }
            let update = update
                .filter(event_deliveries::Column::Id.eq(&model.id))
                .filter(event_deliveries::Column::State.eq(STATE_PENDING));
            let res =
                exec_bumped_via(db, None, update, LiveTopic::Deliveries, Bump::Always).await?;
            if res != 1 {
                continue;
            }
            let Some(updated) = event_deliveries::Entity::find_by_id(&model.id)
                .one(db)
                .await
                .map_err(LibraryError::Orm)?
            else {
                continue;
            };
            return Ok(Some(map_delivery(updated)?));
        }
    }
}

async fn finalize_delivery(
    store: &LibraryStore,
    fence: &EventDeliveryFence,
    state: &str,
    outcome: Option<&str>,
    error: Option<&str>,
) -> Result<bool> {
    let now = now_str();
    let update = event_deliveries::Entity::update_many()
        .col_expr(
            event_deliveries::Column::State,
            sea_orm::sea_query::Expr::value(state),
        )
        .col_expr(
            event_deliveries::Column::Outcome,
            sea_orm::sea_query::Expr::value(outcome.map(str::to_string)),
        )
        .col_expr(
            event_deliveries::Column::ErrorMessage,
            sea_orm::sea_query::Expr::value(error.map(str::to_string)),
        )
        .col_expr(
            event_deliveries::Column::LeaseOwner,
            sea_orm::sea_query::Expr::value(Option::<String>::None),
        )
        .col_expr(
            event_deliveries::Column::LeaseExpiresAt,
            sea_orm::sea_query::Expr::value(Option::<String>::None),
        )
        .col_expr(
            event_deliveries::Column::UpdatedAt,
            sea_orm::sea_query::Expr::value(now),
        )
        .filter(event_deliveries::Column::Id.eq(&fence.delivery_id))
        .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
        .filter(event_deliveries::Column::LeaseOwner.eq(&fence.owner))
        .filter(event_deliveries::Column::LeaseGeneration.eq(fence.generation));
    let res = store
        .exec_bumped(update, LiveTopic::Deliveries, Bump::Always)
        .await?;
    Ok(res == 1)
}

fn is_unique_violation(err: &sea_orm::DbErr) -> bool {
    let s = err.to_string().to_lowercase();
    s.contains("unique") || s.contains("constraint")
}

/// Serialize COUNT+claim per plugin under every isolation level.
async fn lock_plugin_in_flight<C>(
    db: &C,
    in_process: bool,
    plugin_id: &str,
    resource_class: &str,
) -> Result<()>
where
    C: ConnectionTrait + StreamTrait,
{
    let lock = crate::sql_plan::event_inflight_lock(plugin_id, resource_class);
    crate::sql_plan::lock_in_process(db, in_process, &[lock]).await
}

async fn plugin_in_flight_at_cap<C: ConnectionTrait>(
    db: &C,
    plugin_id: &str,
    resource_class: &str,
    max_in_flight: u32,
) -> Result<bool> {
    if max_in_flight == 0 {
        return Ok(true);
    }
    let class = if resource_class.trim().is_empty() {
        EVENT_RESOURCE_CLASS_NETWORK
    } else {
        resource_class.trim()
    };
    let n = event_deliveries::Entity::find()
        .filter(event_deliveries::Column::PluginId.eq(plugin_id))
        .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
        .filter(event_deliveries::Column::ResourceClass.eq(class))
        .count(db)
        .await
        .map_err(LibraryError::Orm)?;
    Ok(n >= u64::from(max_in_flight))
}

/// Longest `source` the outbox accepts (a canonical PluginKey can carry a
/// `file://` URL).
const MAX_EVENT_SOURCE_LEN: usize = 512;

/// Empty is allowed; otherwise a plugin alias (`[a-z0-9_]`) or a canonical
/// PluginKey (`registry:…#pkg`, `platform:…/pkg`, `path:file://…`): printable
/// ASCII without whitespace, at most [`MAX_EVENT_SOURCE_LEN`] characters.
fn validate_event_source(source: &str) -> Result<()> {
    if source.is_empty() {
        return Ok(());
    }
    if source != source.trim() {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "event source `{source}` must not have leading or trailing whitespace"
        )));
    }
    if source.len() < 2 || source.len() > MAX_EVENT_SOURCE_LEN {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "event source `{source}` must be 2–{MAX_EVENT_SOURCE_LEN} characters"
        )));
    }
    if !source
        .chars()
        .all(|c| c.is_ascii_graphic() && c != '\'' && c != '"' && c != '\\')
    {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "event source `{source}` must be printable ASCII without whitespace or quotes"
        )));
    }
    Ok(())
}

fn validate_wake_event_type(event_type: &str) -> Result<()> {
    if event_type.len() > 64
        || event_type.is_empty()
        || !event_type
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "wake event type `{event_type}` must be 1–64 lowercase ascii letters, digits, or `_`"
        )));
    }
    Ok(())
}

fn map_event(m: domain_events::Model) -> Result<DomainEventRecord> {
    Ok(DomainEventRecord {
        id: m.id,
        event_type: m.event_type,
        schema_version: m.schema_version,
        occurred_at: parse_dt(&m.occurred_at),
        account_id: m.account_id,
        source: m.source,
        correlation_id: m.correlation_id,
        causation_id: m.causation_id,
        dedup_key: m.dedup_key,
        payload: m.payload,
        ordering_key: m.ordering_key,
        dispatch_state: m.dispatch_state,
        created_at: parse_dt(&m.created_at),
        wake_pending: m.wake_pending != 0,
        queue_name: queue_name_or_bus(&m.queue_name).to_string(),
        content_type: if m.content_type.is_empty() {
            QUEUE_CONTENT_TYPE_JSON.into()
        } else {
            m.content_type
        },
        deliver_after: if m.deliver_after.is_empty() {
            None
        } else {
            Some(parse_dt(&m.deliver_after))
        },
    })
}

/// RFC 3339 earliest delivery time for `spec`; empty when it may deliver now.
pub fn deliver_after_for(spec: &PublishDomainEventSpec, now: &str) -> String {
    if spec.delay_seconds == 0 {
        return String::new();
    }
    chrono::DateTime::parse_from_rfc3339(now)
        .map(|dt| (dt + Duration::seconds(i64::from(spec.delay_seconds))).to_rfc3339())
        .unwrap_or_default()
}

/// Runs `query` with `take` rows, halving `take` while the adapter reports
/// the result too large ([`is_result_too_large`]), down to one row.
///
/// # Arguments
///
/// * `take` - Rows to ask for first (at least one).
/// * `query` - Runs the read for a row count.
///
/// # Returns
///
/// The rows and the row count that fit, which later batches should reuse.
///
/// # Errors
///
/// Returns the read's error when it is not a result-size refusal, or when
/// even one row does not fit.
async fn shrink_on_large_result<T, F, Fut>(mut take: u64, mut query: F) -> Result<(Vec<T>, u64)>
where
    F: FnMut(u64) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<T>>>,
{
    take = take.max(1);
    loop {
        match query(take).await {
            Ok(rows) => return Ok((rows, take)),
            Err(err) if is_result_too_large(&err) && take > 1 => take /= 2,
            Err(err) => return Err(err),
        }
    }
}

fn map_delivery(m: event_deliveries::Model) -> Result<EventDeliveryRecord> {
    Ok(EventDeliveryRecord {
        id: m.id,
        event_id: m.event_id,
        plugin_id: m.plugin_id,
        idempotency_key: m.idempotency_key,
        state: m.state,
        attempt_count: m.attempt_count,
        max_attempts: m.max_attempts,
        lease_owner: m.lease_owner,
        lease_expires_at: parse_dt_opt(m.lease_expires_at.as_deref()),
        lease_generation: m.lease_generation,
        run_after: parse_dt(&m.run_after),
        invocation_sequence: m.invocation_sequence,
        resume_pending: m.resume_pending != 0,
        checkpoint_json: m.checkpoint_json,
        checkpoint_schema_version: m.checkpoint_schema_version,
        ordering_key: m.ordering_key,
        outcome: m.outcome,
        error_message: m.error_message,
        created_at: parse_dt(&m.created_at),
        updated_at: parse_dt(&m.updated_at),
        cancel_requested: m.cancel_requested != 0,
        resource_class: if m.resource_class.trim().is_empty() {
            EVENT_RESOURCE_CLASS_NETWORK.into()
        } else {
            m.resource_class
        },
        wake_event_type: m.wake_event_type,
        wake_filter_json: m.wake_filter_json,
        wake_grants_json: m.wake_grants_json,
        queue_name: queue_name_or_bus(&m.queue_name).to_string(),
        trace_parent: bookclerk_config::trace_context::TraceParent::from_stored(&m.trace_parent),
    })
}

fn map_node_row(m: event_subscriber_nodes::Model) -> Result<EventSubscriberNodeRecord> {
    let subscriptions: Vec<EventCatalogSubscription> =
        serde_json::from_str(&m.subscriptions_json).unwrap_or_default();
    Ok(EventSubscriberNodeRecord {
        node_id: m.node_id,
        plugin_id: m.plugin_id,
        subscriptions,
        enabled: m.enabled != 0,
        heartbeat_at: parse_dt(&m.heartbeat_at),
    })
}

async fn node_plugin_subscriptions<C: ConnectionTrait>(
    db: &C,
    node_id: &str,
    plugin_id: &str,
) -> Result<Option<Vec<EventCatalogSubscription>>> {
    let Some(row) = event_subscriber_nodes::Entity::find()
        .filter(event_subscriber_nodes::Column::NodeId.eq(node_id))
        .filter(event_subscriber_nodes::Column::PluginId.eq(plugin_id))
        .one(db)
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(None);
    };
    if row.enabled == 0 {
        return Ok(None);
    }
    Ok(Some(
        serde_json::from_str(&row.subscriptions_json).unwrap_or_default(),
    ))
}

async fn ensure_event_outbox_stats<C: ConnectionTrait>(
    db: &C,
) -> Result<event_outbox_stats::Model> {
    if let Some(row) = event_outbox_stats::Entity::find_by_id(EVENT_OUTBOX_STATS_ID)
        .one(db)
        .await
        .map_err(LibraryError::Orm)?
    {
        return Ok(row);
    }
    let model = event_outbox_stats::ActiveModel {
        id: Set(EVENT_OUTBOX_STATS_ID),
        retries_total: Set(0),
        suspensions_total: Set(0),
        dead_letters_total: Set(0),
        dispatch_latency_ms_sum: Set(0),
        dispatch_count: Set(0),
        handler_latency_ms_sum: Set(0),
        handler_count: Set(0),
    };
    match event_outbox_stats::Entity::insert(model)
        .on_conflict(
            sea_orm::sea_query::OnConflict::column(event_outbox_stats::Column::Id)
                .do_nothing()
                .to_owned(),
        )
        .exec(db)
        .await
    {
        Ok(_) => {}
        Err(err) if is_unique_violation(&err) => {}
        Err(err) => return Err(LibraryError::Orm(err)),
    }
    event_outbox_stats::Entity::find_by_id(EVENT_OUTBOX_STATS_ID)
        .one(db)
        .await
        .map_err(LibraryError::Orm)?
        .ok_or_else(|| LibraryError::Other(anyhow!("event_outbox_stats singleton missing")))
}

async fn bump_event_stats<C>(
    db: &C,
    in_process: bool,
    retries: i64,
    suspensions: i64,
    dead_letters: i64,
    dispatch_latency_ms: Option<i64>,
    handler_latency_ms: Option<i64>,
) -> Result<()>
where
    C: ConnectionTrait + StreamTrait,
{
    let _ = ensure_event_outbox_stats(db).await?;
    let (dispatch_sum, dispatch_n) = match dispatch_latency_ms {
        Some(ms) => (ms, 1i64),
        None => (0, 0),
    };
    let (handler_sum, handler_n) = match handler_latency_ms {
        Some(ms) => (ms, 1i64),
        None => (0, 0),
    };
    exec_host_sql(
        db,
        in_process,
        "UPDATE event_outbox_stats SET \
            retries_total = retries_total + ?, \
            suspensions_total = suspensions_total + ?, \
            dead_letters_total = dead_letters_total + ?, \
            dispatch_latency_ms_sum = dispatch_latency_ms_sum + ?, \
            dispatch_count = dispatch_count + ?, \
            handler_latency_ms_sum = handler_latency_ms_sum + ?, \
            handler_count = handler_count + ? \
         WHERE id = ?",
        [
            retries.into(),
            suspensions.into(),
            dead_letters.into(),
            dispatch_sum.into(),
            dispatch_n.into(),
            handler_sum.into(),
            handler_n.into(),
            EVENT_OUTBOX_STATS_ID.into(),
        ],
    )
    .await?;
    Ok(())
}

async fn sanitize_unknown_event_resource_class_on<C: ConnectionTrait>(
    db: &C,
    store: Option<&LibraryStore>,
    now_s: &str,
) -> Result<()> {
    let suspects = event_deliveries::Entity::find()
        .filter(event_deliveries::Column::State.eq(STATE_PENDING))
        .filter(event_deliveries::Column::ResourceClass.ne(EVENT_RESOURCE_CLASS_NETWORK))
        .filter(event_deliveries::Column::ResourceClass.ne(""))
        .limit(32)
        .all(db)
        .await
        .map_err(LibraryError::Orm)?;
    for model in suspects {
        let reason = format!("unknown event resource class `{}`", model.resource_class);
        let reject = event_deliveries::Entity::update_many()
            .col_expr(
                event_deliveries::Column::State,
                sea_orm::sea_query::Expr::value(STATE_REJECTED),
            )
            .col_expr(
                event_deliveries::Column::Outcome,
                sea_orm::sea_query::Expr::value(Some("reject".to_string())),
            )
            .col_expr(
                event_deliveries::Column::ErrorMessage,
                sea_orm::sea_query::Expr::value(Some(reason)),
            )
            .col_expr(
                event_deliveries::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now_s.to_string()),
            )
            .filter(event_deliveries::Column::Id.eq(&model.id))
            .filter(event_deliveries::Column::State.eq(STATE_PENDING));
        exec_bumped_via(db, store, reject, LiveTopic::Deliveries, Bump::Always).await?;
    }
    Ok(())
}

#[cfg(test)]
mod placeholder_tests {
    use super::*;

    /// A batch the adapter refuses as too large is retried at half the rows
    /// until it fits; any other error, or a refusal at one row, is returned.
    #[tokio::test]
    async fn event_scan_batches_shrink_until_the_result_fits() {
        let too_large = || {
            LibraryError::LimitExceeded(bookclerk_plugin_abi::LimitExceeded::new(
                "maxResultBytes",
                262_144,
                300_000,
            ))
        };
        let mut asked = Vec::new();
        let (rows, take) = shrink_on_large_result(64, |take| {
            asked.push(take);
            let outcome = if take > 10 {
                Err(too_large())
            } else {
                Ok(vec![take; 1])
            };
            async move { outcome }
        })
        .await
        .expect("a batch that fits");
        assert_eq!(asked, vec![64, 32, 16, 8]);
        assert_eq!((rows, take), (vec![8], 8));

        let err = shrink_on_large_result::<u64, _, _>(4, |_| async { Err(too_large()) })
            .await
            .expect_err("one row still too large");
        assert!(is_result_too_large(&err));

        let mut calls = 0;
        let err = shrink_on_large_result::<u64, _, _>(4, |_| {
            calls += 1;
            async { Err(LibraryError::missing(EntityKind::DomainEvent)) }
        })
        .await
        .expect_err("other errors pass through");
        assert!(matches!(err, LibraryError::NotFound(_)));
        assert_eq!(calls, 1);
    }

    #[test]
    fn host_wake_sql_stays_canonical_question_marks() {
        let sql = wake_fenced_update_sql(3);
        assert_eq!(sql.matches('?').count(), wake_delivery_update_bind_count(3));
        assert!(
            !sql.contains('$'),
            "host SQL must not embed Postgres $n placeholders: {sql}"
        );
    }

    #[test]
    fn wake_fenced_update_full_page_stays_under_the_minimum_bind_limit() {
        let cap = usize::try_from(bookclerk_plugin_abi::HOST_MIN_BINDS).unwrap_or(0);
        let page = usize::try_from(crate::wake_page_for_max_binds(
            bookclerk_plugin_abi::HOST_MIN_BINDS,
        ))
        .unwrap_or(0);
        let sql = wake_fenced_update_sql(page);
        let binds = sql.matches('?').count();
        assert_eq!(binds, wake_delivery_update_bind_count(page));
        assert!(
            binds <= cap,
            "full-page wake UPDATE bind count {binds} exceeds the minimum {cap}"
        );
        assert!(
            page <= cap,
            "wake page {page} exceeds the minimum {cap} for parent SELECT IN"
        );
        assert!(wake_in_chunk_size(cap) + WAKE_UPDATE_FIXED_BINDS <= cap);
    }

    #[test]
    fn missing_dispatched_events_sql_typechecks_against_host_env() {
        let sql = "SELECT e.id FROM domain_events e \
             WHERE e.dispatch_state = 'dispatched' \
               AND e.created_at > ? \
               AND e.event_type IN (?) \
               AND NOT EXISTS ( \
                 SELECT 1 FROM event_deliveries d \
                 WHERE d.event_id = e.id AND d.plugin_id = ? \
               ) \
             ORDER BY e.created_at ASC, e.id ASC LIMIT ?";
        let req = bookclerk_plugin_abi::ExecuteRequest {
            operation_id: "reconcile".into(),
            request_hash: String::new(),
            deadline_unix_ms: 0,
            statements: vec![bookclerk_plugin_abi::TypedDbStatement {
                sql: sql.into(),
                parameters: vec![
                    bookclerk_plugin_abi::DbValue::Text("t".into()),
                    bookclerk_plugin_abi::DbValue::Text("book_acquired".into()),
                    bookclerk_plugin_abi::DbValue::Text("echo".into()),
                    bookclerk_plugin_abi::DbValue::Int64(200),
                ],
                kind: bookclerk_plugin_abi::DbPlanStatementKind::Select,
                max_rows: 200,
                result_selection: bookclerk_plugin_abi::DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
        };
        bookclerk_plugin_abi::typecheck_execute_request_proofs(
            &req,
            &crate::migrations::host_sql_type_env(),
        )
        .expect("reconcile leftover SELECT must typecheck");
    }
}
