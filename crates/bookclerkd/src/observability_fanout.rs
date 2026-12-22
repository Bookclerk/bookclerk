//! Asking the other shared nodes' observability stores for the rows they
//! hold in memory, so a query shows the last minutes from every node.
//!
//! Every replica of a store pages its files out to the same bucket, so any
//! node's store reads every node's history; only the rows each replica has
//! not written yet live elsewhere. Before a query runs, the node that
//! takes it publishes an [`NodeMessage::ObservabilityHotAsk`] on each other
//! live shared node's queue (`node.<id>`, the link the library's own
//! daemons already share, woken across nodes by the database's commit
//! notices). Each node asks its replica through
//! `ObservabilityDestination.hotRows` and publishes the answer back on the
//! asker's queue: the rows themselves when they fit
//! `maxObservabilityHotRowsBytes`, so one queue message carries them, or
//! `pagedOutFiles` once the replica wrote them to its files, where the
//! asking store reads them. A node that has not answered by the deadline,
//! or could not, is named in the query's answer as partial. A node whose
//! replica is being stopped is asked too until it reports the stop, since
//! it writes its last rows out as it stops.
//!
//! Branches keep their own library and their own store, so only shared
//! nodes are asked.

use std::collections::{BTreeSet, HashMap};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use bookclerk_control_plane::{
    is_node_consumer_id, list_deployments_for_instance, list_node_statuses, list_nodes,
    load_observation, publish_node_message, DeploymentStatus, NodeKind, NodeMessage,
    PluginDeployment, PluginInstanceId,
};
use bookclerk_library::{DomainEventRecord, EventDeliveryRecord, LibraryStore};
use bookclerk_plugin_abi::observability::{checked_hot_rows, CheckedHotRows};
use bookclerk_plugin_abi::{
    ObservabilityHotReply, ObservabilityHotRequest, ObservabilityHotRows, ObservabilityHotTable,
    ObservabilityPagedOutFiles, ObservabilityQuery, PluginError, MAX_OBSERVABILITY_HOT_ROWS_BYTES,
};
use serde::Serialize;
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::api::AppState;

pub use bookclerkd_core::route_budgets::FAN_OUT_DEADLINE;
/// Most other replicas one query asks (three tables each fill
/// `maxObservabilityQueryExtraTables`); the rest are named partial.
pub(crate) const MAX_REPLICAS: usize = 32;
/// Most bytes all replicas' answers may carry together, Parquet and keys:
/// the query that carries them to a workerd store must fit its 512 KiB
/// `/invoke` body once base64-encoded, with room for the rest. Each
/// replica is asked for its share, so one with more rows pages them out.
pub(crate) const MAX_FAN_OUT_BYTES: u32 = 256 * 1024;

/// The `node` a partial answer names when the other replicas could not
/// be listed, so it cannot say which nodes' rows are missing.
pub(crate) const ANY_NODE: &str = "*";
/// How far past an ask's deadline, by this node's clock, it is still
/// answered: the deadline comes from the asker's clock, and the two may
/// disagree by this much without asks being dropped.
pub(crate) const ASK_CLOCK_SLACK_MS: i64 = 60_000;

/// Longest a node message's ack, and then its payload clear, may each
/// hold the delivery worker.
const CLEAR_BUDGET: Duration = Duration::from_secs(5);

/// One node's answer on its way to the query waiting for it.
#[derive(Debug, PartialEq)]
struct Arrival {
    /// The node that answered.
    node: String,
    /// What it answered.
    reply: ObservabilityHotReply,
    /// When this process took the answer from its queue. The query judges
    /// its deadline by this, not by when it gets round to reading it.
    at: tokio::time::Instant,
}

/// Answers on their way to the queries waiting for them, by request id.
type Waiters = HashMap<String, mpsc::UnboundedSender<Arrival>>;

/// The queries waiting for answers now.
static WAITERS: LazyLock<Mutex<Waiters>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Locks [`WAITERS`], recovering from a poisoned lock (the map stays
/// consistent: every change is one insert or remove).
fn waiters() -> std::sync::MutexGuard<'static, Waiters> {
    WAITERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A node whose rows the answer lacks, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub(crate) struct PartialNode {
    /// The node's id.
    #[schema(example = "6f1c2d3e-4b5a-6978-8a9b-0c1d2e3f4a5b")]
    pub(crate) node: String,
    /// Why its last minutes are missing.
    #[schema(example = "did not answer within 8 s")]
    pub(crate) reason: String,
}

/// What one other replica handed over.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Contribution {
    /// The node it runs on.
    pub(crate) node: String,
    /// Its rows in memory, one entry per table that had any.
    pub(crate) tables: Vec<ObservabilityHotTable>,
    /// Files those rows already cover.
    pub(crate) skip_keys: Vec<String>,
    /// Files it wrote its rows to instead of handing them over.
    pub(crate) paged_out_keys: Vec<String>,
}

/// What the other replicas handed over for one request, which may run
/// more than one query over it.
#[derive(Debug, Default)]
pub(crate) struct FanOut {
    /// What each replica that answered handed over.
    pub(crate) contributions: Vec<Contribution>,
    /// Nodes whose rows are missing, each once.
    pub(crate) partial: Vec<PartialNode>,
}

impl FanOut {
    /// Puts what the replicas handed over for `tables` into `request`: the
    /// rows of those tables, the files to skip of the replicas that sent
    /// any (a replica that sent none for this query has no rows in it that
    /// its files would repeat), and every replica's files to read.
    ///
    /// # Returns
    ///
    /// Whether `request` now carries rows, which the store may refuse.
    pub(crate) fn fill(&self, request: &mut ObservabilityQuery, tables: &[String]) -> bool {
        request.extra_rows = self
            .contributions
            .iter()
            .flat_map(|from| &from.tables)
            .filter(|rows| tables.contains(&rows.table))
            .cloned()
            .collect();
        request.skip_keys = self
            .contributions
            .iter()
            .filter(|from| from.tables.iter().any(|rows| tables.contains(&rows.table)))
            .flat_map(|from| from.skip_keys.iter().cloned())
            .collect();
        request.paged_out_keys = self
            .contributions
            .iter()
            .flat_map(|from| from.paged_out_keys.iter().cloned())
            .collect();
        !request.extra_rows.is_empty()
    }

    /// Drops the replicas' rows of `tables`, which the store refused with
    /// `reason`, and names the nodes that sent any partial. A replica that
    /// sent rows of other tables alone keeps them, and is not named.
    pub(crate) fn drop_rows(&mut self, tables: &[String], reason: &str) {
        let (dropped, kept): (Vec<Contribution>, Vec<Contribution>) =
            std::mem::take(&mut self.contributions)
                .into_iter()
                .partition(|from| from.tables.iter().any(|rows| tables.contains(&rows.table)));
        self.contributions = kept;
        for mut from in dropped {
            self.add_partial(&from.node, reason);
            from.tables.retain(|rows| !tables.contains(&rows.table));
            // Without its rows, the files it has written since are read
            // like any other; its rows of another table still need them
            // skipped.
            if !from.tables.is_empty() {
                self.contributions.push(from);
            }
        }
    }

    /// Names the nodes whose files the store left out of an answer
    /// (`omitted` entries of the query's `pagedOutKeys`) partial. An entry
    /// no replica named is ignored.
    pub(crate) fn name_omitted(&mut self, omitted: &[String]) {
        let nodes: Vec<String> = self
            .contributions
            .iter()
            .filter(|from| from.paged_out_keys.iter().any(|key| omitted.contains(key)))
            .map(|from| from.node.clone())
            .collect();
        for node in nodes {
            self.add_partial(
                &node,
                "its last minutes did not fit what one query may read",
            );
        }
    }

    /// Names `node` partial, unless it already is.
    fn add_partial(&mut self, node: &str, reason: &str) {
        if self.partial.iter().all(|partial| partial.node != node) {
            self.partial.push(PartialNode {
                node: node.to_string(),
                reason: reason.to_string(),
            });
        }
    }
}

/// The store tables a query's SQL reads, so other replicas send their
/// unwritten rows of just those (see
/// [`bookclerk_observability::query_tables::store_tables_read`]).
pub(crate) fn tables_named(sql: &str) -> Vec<String> {
    bookclerk_observability::query_tables::store_tables_read(sql)
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// Whether `deployment`'s node may still hold rows it has not written: the
/// deployment runs there, or it is meant to stop and the node has not
/// reported the stop yet. A node reports it once the store has stopped, and
/// a store writes its last rows out as it stops.
///
/// # Errors
///
/// When the node's report cannot be read.
async fn may_hold_rows(
    library: &LibraryStore,
    deployment: &PluginDeployment,
) -> anyhow::Result<bool> {
    if deployment.desired.runs() {
        return Ok(true);
    }
    Ok(
        load_observation(library, &deployment.deployment_id, &deployment.node_id)
            .await?
            .is_some_and(|seen| seen.status != DeploymentStatus::Retired),
    )
}

/// The other live shared nodes whose replica of `instance` may hold rows
/// ([`may_hold_rows`]): those to ask (at most [`MAX_REPLICAS`], all on this
/// node's Bookclerk version) and those left out, with why.
async fn other_replicas(
    library: &LibraryStore,
    instance: &str,
    me: &str,
) -> anyhow::Result<(Vec<String>, Vec<PartialNode>)> {
    let instance = PluginInstanceId::parse(instance)?;
    let nodes = list_nodes(library).await?;
    let my_version = nodes
        .iter()
        .find(|node| node.node_id == me)
        .map(|node| node.software_version.clone());
    let shared: HashMap<String, String> = nodes
        .into_iter()
        .filter(|node| node.kind == NodeKind::Shared)
        .map(|node| (node.node_id, node.software_version))
        .collect();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let live: BTreeSet<String> = list_node_statuses(library)
        .await?
        .into_iter()
        .filter(|status| status.is_live(now_ms))
        .map(|status| status.node_id)
        .collect();
    let mut running: BTreeSet<String> = BTreeSet::new();
    for deployment in list_deployments_for_instance(library, &instance).await? {
        let node = &deployment.node_id;
        if node != me && live.contains(node) && may_hold_rows(library, &deployment).await? {
            running.insert(deployment.node_id);
        }
    }
    let mut ask = Vec::new();
    let mut left_out = Vec::new();
    for node in running {
        let Some(version) = shared.get(&node) else {
            continue;
        };
        // A node on another version may not know the ask, and would only
        // make every query wait out the deadline.
        if my_version.as_ref().is_some_and(|mine| mine != version) {
            left_out.push(PartialNode {
                node,
                reason: format!("runs Bookclerk {version}, not this node's version"),
            });
        } else if ask.len() < MAX_REPLICAS {
            ask.push(node);
        } else {
            left_out.push(PartialNode {
                node,
                reason: format!("more than {MAX_REPLICAS} stores run; this one was not asked"),
            });
        }
    }
    Ok((ask, left_out))
}

/// The bytes each of `replicas` may answer: an even share of
/// [`MAX_FAN_OUT_BYTES`], at most `maxObservabilityHotRowsBytes`.
fn share_of(replicas: usize) -> u32 {
    let replicas = u32::try_from(replicas.max(1)).unwrap_or(u32::MAX);
    (MAX_FAN_OUT_BYTES / replicas).min(MAX_OBSERVABILITY_HOT_ROWS_BYTES)
}

/// Takes a query's entry out of [`WAITERS`] when the query ends, also
/// when its request is dropped while it waits.
struct WaiterGuard(String);

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        waiters().remove(&self.0);
    }
}

/// Asks every other live replica of `instance` for its rows in memory and
/// waits for the answers.
///
/// # Arguments
///
/// * `state` - This daemon.
/// * `instance` - The store's plugin instance id.
/// * `request` - The tables and range to ask for (`max_bytes` is set
///   here).
/// * `until` - When the whole request must be done; the wait is
///   [`FAN_OUT_DEADLINE`], or what is left until then when that is less.
///
/// # Returns
///
/// What each replica handed over and the nodes missing. When the other
/// replicas cannot be listed, none is asked and the answer names node
/// [`ANY_NODE`] as partial, with the reason; so does a node whose own
/// identity cannot be read.
pub(crate) async fn ask_replicas(
    state: &AppState,
    instance: &str,
    mut request: ObservabilityHotRequest,
    until: tokio::time::Instant,
) -> FanOut {
    // One clock for listing, asking and waiting: slow publication eats
    // into the wait rather than adding to it, so the fan-out never
    // outlasts its deadline.
    let started = tokio::time::Instant::now();
    let deadline = until
        .saturating_duration_since(started)
        .min(FAN_OUT_DEADLINE);
    let until = started.checked_add(deadline).unwrap_or(started);
    let library = state.library_snapshot().await;
    let files_dir = state.config.read().await.paths().files_dir.clone();
    // The identity is created when missing, so no id means it could not
    // be read: the other replicas cannot be asked, which the answer says.
    let Some(me) = crate::node_queue::node_id(&files_dir) else {
        return FanOut {
            partial: vec![PartialNode {
                node: ANY_NODE.to_string(),
                reason: "this node's identity could not be read, so no other replica was asked"
                    .to_string(),
            }],
            ..FanOut::default()
        };
    };
    let (nodes, over) =
        match tokio::time::timeout_at(until, other_replicas(&library, instance, &me))
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the replica list timed out")))
        {
            Ok(found) => found,
            Err(err) => {
                warn!(error = %err, "could not list the other observability store replicas");
                return FanOut {
                    partial: vec![PartialNode {
                        node: ANY_NODE.to_string(),
                        reason: format!("the other replicas could not be listed: {err}"),
                    }],
                    ..FanOut::default()
                };
            }
        };
    let mut out = FanOut {
        partial: over,
        ..FanOut::default()
    };
    if nodes.is_empty() {
        return out;
    }
    request.max_bytes = share_of(nodes.len());
    let request_id = uuid::Uuid::new_v4().to_string();
    let (tx, mut rx) = mpsc::unbounded_channel();
    waiters().insert(request_id.clone(), tx);
    let _guard = WaiterGuard(request_id.clone());
    let deadline_unix_ms = chrono::Utc::now()
        .timestamp_millis()
        .saturating_add(i64::try_from(deadline.as_millis()).unwrap_or(i64::MAX));
    let mut waiting: BTreeSet<String> = BTreeSet::new();
    for node in &nodes {
        let ask = NodeMessage::ObservabilityHotAsk {
            request_id: request_id.clone(),
            reply_node: me.clone(),
            instance_id: instance.to_string(),
            request: request.clone(),
            deadline_unix_ms,
        };
        match tokio::time::timeout_at(until, publish_node_message(&library, node, &ask)).await {
            Ok(Ok(())) => {
                waiting.insert(node.clone());
            }
            Ok(Err(err)) => out.partial.push(PartialNode {
                node: node.clone(),
                reason: format!("could not be asked: {err}"),
            }),
            Err(_) => out.partial.push(PartialNode {
                node: node.clone(),
                reason: "could not be asked in time".into(),
            }),
        }
    }
    gather(&mut rx, &mut waiting, until, request.max_bytes, &mut out).await;
    out.partial
        .extend(waiting.into_iter().map(|node| PartialNode {
            node,
            reason: format!("did not answer within {} s", deadline.as_secs()),
        }));
    out
}

/// Reads the answers of the nodes in `waiting` into `out` until each has
/// answered or `until` passes, taking them off `waiting`.
///
/// # Arguments
///
/// * `rx` - The answers.
/// * `waiting` - The nodes still owed an answer; an answer from any other
///   node is ignored.
/// * `until` - When to stop waiting. An answer that arrived by then
///   counts, even when it is read later; one that arrived later does not,
///   even when the wait has not been polled since.
/// * `max_bytes` - The share each answer must fit.
/// * `out` - Where what they handed over and refused answers go.
async fn gather(
    rx: &mut mpsc::UnboundedReceiver<Arrival>,
    waiting: &mut BTreeSet<String>,
    until: tokio::time::Instant,
    max_bytes: u32,
    out: &mut FanOut,
) {
    let wait = tokio::time::sleep_until(until);
    tokio::pin!(wait);
    let mut carried: usize = 0;
    let budget = usize::try_from(MAX_FAN_OUT_BYTES).unwrap_or(usize::MAX);
    while !waiting.is_empty() {
        let answer = tokio::select! {
            answer = rx.recv() => answer,
            // Past the deadline, answers already queued are still read: when
            // asking used up the time, a node that answered early counts.
            () = &mut wait => rx.try_recv().ok(),
        };
        let Some(Arrival { node, reply, at }) = answer else {
            break;
        };
        if at > until || !waiting.remove(&node) {
            continue;
        }
        let from = match checked_hot_rows(reply, max_bytes) {
            Ok(CheckedHotRows::Rows { tables, skip_keys }) => Contribution {
                node,
                tables,
                skip_keys,
                paged_out_keys: Vec::new(),
            },
            Ok(CheckedHotRows::PagedOut { keys }) => Contribution {
                node,
                paged_out_keys: keys,
                ..Contribution::default()
            },
            Err(err) => {
                out.add_partial(&node, &err.to_string());
                continue;
            }
        };
        let size = from
            .tables
            .iter()
            .map(|t| t.parquet.len())
            .chain(from.skip_keys.iter().map(String::len))
            .chain(from.paged_out_keys.iter().map(String::len))
            .sum::<usize>();
        // Each answer fits its share, so this holds unless a node answered
        // past it; such an answer is left out whole, keys too.
        if carried.saturating_add(size) > budget {
            out.add_partial(&from.node, "its rows did not fit the query");
            continue;
        }
        carried = carried.saturating_add(size);
        out.contributions.push(from);
    }
}

/// Handles a delivery on this node's own queue when it is an
/// observability ask or answer, acks it, and then clears its payload
/// (records in flight are not kept in the outbox).
///
/// # Returns
///
/// Whether the delivery was one; the caller handles every other message.
pub(crate) async fn try_run_delivery(
    state: &AppState,
    library: &LibraryStore,
    event: &DomainEventRecord,
    delivery: &EventDeliveryRecord,
) -> bool {
    if !is_node_consumer_id(&delivery.plugin_id) {
        return false;
    }
    let Ok(message) = serde_json::from_str::<NodeMessage>(&event.payload) else {
        return false;
    };
    if !run_message(state, library, message).await {
        return false;
    }
    // The ack is bounded too: one that stalls is left to lease recovery,
    // which hands the delivery out again, rather than hold this worker.
    let acked = tokio::time::timeout(CLEAR_BUDGET, library.ack_event_delivery(&delivery.fence()))
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the ack timed out").into()));
    match acked {
        // An ask or answer is only useful in flight, and an answer can
        // carry tens of KiB of records: once handled, its payload is
        // dropped rather than kept until the outbox's retention prunes it.
        // The clear is bounded so a stalled database cannot hold this
        // worker: a payload left behind is cleared by the hourly
        // stale-message pass instead.
        Ok(true) => {
            match tokio::time::timeout(
                CLEAR_BUDGET,
                library.clear_event_payload(&event.id, &event.queue_name),
            )
            .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => {
                    warn!(event_id = %event.id, error = %err, "could not clear a node message");
                }
                Err(_) => {
                    warn!(event_id = %event.id, "clearing a node message timed out");
                }
            }
        }
        Ok(false) => {}
        Err(err) => {
            warn!(delivery_id = %delivery.id, error = %err, "node queue ack failed");
        }
    }
    true
}

/// Acts on `message` when it is an observability ask (answers it unless
/// its deadline passed) or answer (hands it to the query waiting for it).
///
/// # Returns
///
/// Whether it was one.
pub(crate) async fn run_message(
    state: &AppState,
    library: &LibraryStore,
    message: NodeMessage,
) -> bool {
    match message {
        NodeMessage::ObservabilityHotAsk {
            request_id,
            reply_node,
            instance_id,
            request,
            deadline_unix_ms,
        } => {
            if ask_is_current(deadline_unix_ms, chrono::Utc::now().timestamp_millis()) {
                // The asker's deadline is on its own clock, so this node
                // does not time its work by it: it gets the asker's whole
                // wait, and an answer that arrives late is dropped there.
                answer_ask(
                    state,
                    library,
                    request_id,
                    &reply_node,
                    &instance_id,
                    request,
                    FAN_OUT_DEADLINE,
                )
                .await;
            } else {
                debug!(%request_id, "observability ask arrived long after its deadline");
            }
            true
        }
        NodeMessage::ObservabilityHotAnswer {
            request_id,
            node_id,
            reply,
        } => {
            let at = tokio::time::Instant::now();
            let waiter = waiters().get(&request_id).cloned();
            if let Some(waiter) = waiter {
                let _ = waiter.send(Arrival {
                    node: node_id,
                    reply,
                    at,
                });
            }
            true
        }
        NodeMessage::DeploymentChanged { .. }
        | NodeMessage::InstallChanged { .. }
        | NodeMessage::PlacementChanged { .. }
        | NodeMessage::ConfigurationChanged { .. }
        | NodeMessage::NodeRevoked { .. }
        | NodeMessage::CatalogAsked {}
        | NodeMessage::RequestsQueued {}
        | NodeMessage::PersonChanged {} => false,
    }
}

/// Whether an ask whose deadline is `deadline_unix_ms` (the asker's
/// clock) is still worth answering at `now_ms` (this node's clock): until
/// [`ASK_CLOCK_SLACK_MS`] past it, so clocks that disagree by less never
/// drop an ask the asker still waits for, while one left in a queue for
/// minutes is not answered.
fn ask_is_current(deadline_unix_ms: i64, now_ms: i64) -> bool {
    now_ms.saturating_sub(deadline_unix_ms) <= ASK_CLOCK_SLACK_MS
}

/// Asks this node's replica of `instance_id` and publishes its answer on
/// `reply_node`'s queue. The asker waits [`FAN_OUT_DEADLINE`] at most, so
/// the replica's answer and its publication together get `left` (that
/// long) and no more: this holds a delivery worker until it ends.
async fn answer_ask(
    state: &AppState,
    library: &LibraryStore,
    request_id: String,
    reply_node: &str,
    instance_id: &str,
    request: ObservabilityHotRequest,
    left: Duration,
) {
    let Some(me) = crate::node_queue::node_id(&state.config.read().await.paths().files_dir) else {
        return;
    };
    // One deadline covers the store's answer and both publications, so a
    // stalled database never holds the delivery worker past it.
    let deadline = tokio::time::Instant::now() + left;
    let Ok(reply) = tokio::time::timeout_at(
        deadline,
        local_hot_rows(state, instance_id, request, deadline),
    )
    .await
    else {
        debug!(%request_id, "the observability store answered after the ask's deadline");
        return;
    };
    let mut answer = NodeMessage::ObservabilityHotAnswer {
        request_id: request_id.clone(),
        node_id: me.clone(),
        reply,
    };
    let published =
        tokio::time::timeout_at(deadline, publish_node_message(library, reply_node, &answer)).await;
    let Ok(published) = published else {
        debug!(%request_id, "the observability answer was not published by the ask's deadline");
        return;
    };
    if let Err(err) = published {
        // Most likely the answer did not fit a queue message; say so, so
        // the asker names this node rather than waiting out its deadline.
        warn!(%request_id, error = %err, "could not publish an observability answer");
        answer = NodeMessage::ObservabilityHotAnswer {
            request_id,
            node_id: me,
            reply: ObservabilityHotReply::Err(PluginError::unavailable(format!(
                "the answer could not be sent: {err}"
            ))),
        };
        let _ =
            tokio::time::timeout_at(deadline, publish_node_message(library, reply_node, &answer))
                .await;
    }
}

/// What this node's replica of `instance_id` answers to `request` by
/// `until`, when the call to it ends too.
async fn local_hot_rows(
    state: &AppState,
    instance_id: &str,
    request: ObservabilityHotRequest,
    until: tokio::time::Instant,
) -> ObservabilityHotReply {
    let integration = {
        let integrations = state.integrations.read().await;
        integrations
            .all()
            .iter()
            .find(|i| i.plugin_instance_id() == Some(instance_id))
            .cloned()
    };
    let Some(integration) = integration else {
        return ObservabilityHotReply::Err(PluginError::unavailable(
            "the observability store does not run on this node now",
        ));
    };
    match integration.observability_hot_rows(request, until).await {
        Ok(Ok(CheckedHotRows::Rows { tables, skip_keys })) => {
            ObservabilityHotReply::Rows(ObservabilityHotRows { tables, skip_keys })
        }
        Ok(Ok(CheckedHotRows::PagedOut { keys })) if keys.is_empty() => {
            ObservabilityHotReply::PagedOut
        }
        Ok(Ok(CheckedHotRows::PagedOut { keys })) => {
            ObservabilityHotReply::PagedOutFiles(ObservabilityPagedOutFiles { keys })
        }
        Ok(Err(err)) => ObservabilityHotReply::Err(err),
        Err(err) => ObservabilityHotReply::Err(PluginError::unavailable(err.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_replica_gets_a_share_that_fits_the_query() {
        assert_eq!(share_of(0), MAX_OBSERVABILITY_HOT_ROWS_BYTES);
        assert_eq!(share_of(6), MAX_OBSERVABILITY_HOT_ROWS_BYTES);
        assert_eq!(share_of(32), 8 * 1024);
        for replicas in 1..=MAX_REPLICAS {
            let all = u64::from(share_of(replicas)) * u64::try_from(replicas).unwrap();
            assert!(all <= u64::from(MAX_FAN_OUT_BYTES));
        }
    }

    #[test]
    fn tables_are_the_ones_a_query_reads() {
        assert_eq!(
            tables_named("SELECT * FROM logs, downloads WHERE a IN (1, 2)"),
            ["logs", "data_points"]
        );
    }

    #[tokio::test]
    async fn answers_reach_the_query_waiting_for_them() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        waiters().insert("r1".into(), tx);
        let waiter = waiters().get("r1").cloned().expect("waiter");
        let answer = || {
            arrival(
                "n1",
                ObservabilityHotReply::PagedOut,
                tokio::time::Instant::now(),
            )
        };
        waiter.send(answer()).expect("send");
        waiters().remove("r1");
        let got = rx.recv().await.expect("answer");
        assert_eq!((got.node, got.reply), (answer().node, answer().reply));
    }

    /// `node`'s answer `reply`, taken from the queue at `at`.
    fn arrival(node: &str, reply: ObservabilityHotReply, at: tokio::time::Instant) -> Arrival {
        Arrival {
            node: node.into(),
            reply,
            at,
        }
    }

    /// The nodes that handed rows over.
    fn rows_from(out: &FanOut) -> Vec<&str> {
        out.contributions
            .iter()
            .filter(|from| !from.tables.is_empty())
            .map(|from| from.node.as_str())
            .collect()
    }

    /// Rows of `table` with one key to skip.
    fn handed(node: &str, tables: &[&str]) -> Contribution {
        Contribution {
            node: node.into(),
            tables: tables
                .iter()
                .map(|table| ObservabilityHotTable {
                    table: (*table).into(),
                    parquet: parquet(),
                })
                .collect(),
            skip_keys: vec![format!("after:{node}-1")],
            paged_out_keys: vec![],
        }
    }

    #[test]
    fn a_refused_table_drops_only_the_replicas_that_sent_it() {
        let paged = Contribution {
            node: "paged".into(),
            paged_out_keys: vec!["after:paged-4".into()],
            ..Contribution::default()
        };
        let mut out = FanOut {
            contributions: vec![
                handed("spans-only", &["spans"]),
                handed("both", &["spans", "logs"]),
                handed("logs-only", &["logs"]),
                paged,
            ],
            partial: Vec::new(),
        };
        let logs = ["logs".to_string()];
        let mut request = ObservabilityQuery::default();
        assert!(out.fill(&mut request, &logs));
        assert_eq!(request.extra_rows.len(), 2, "only the query's table goes");
        assert_eq!(request.skip_keys, ["after:both-1", "after:logs-only-1"]);
        assert_eq!(request.paged_out_keys, ["after:paged-4"]);

        out.drop_rows(&logs, "refused");
        let named =
            |out: &FanOut| -> Vec<String> { out.partial.iter().map(|p| p.node.clone()).collect() };
        assert_eq!(named(&out), ["both", "logs-only"]);
        assert!(!out.fill(&mut request, &logs));
        assert!(
            request.skip_keys.is_empty(),
            "the files of a replica whose rows were refused are read"
        );
        assert!(out.fill(&mut request, &["spans".to_string()]));
        assert_eq!(request.extra_rows.len(), 2, "the spans still go");
        assert_eq!(request.skip_keys, ["after:spans-only-1", "after:both-1"]);

        // A node is named once, for the first reason.
        out.drop_rows(&["spans".to_string()], "refused again");
        assert_eq!(named(&out), ["both", "logs-only", "spans-only"]);
        out.name_omitted(&["after:nobody-1".into()]);
        assert_eq!(out.partial.len(), 3, "a key nobody named is ignored");
        out.name_omitted(&["after:paged-4".into()]);
        assert_eq!(out.partial[3].node, "paged");
        assert!(out.partial[3].reason.contains("did not fit"));
    }

    use crate::observability_query::tests::{daemon, run_store};
    use bookclerk_control_plane::{
        ensure_plugin_deployment, record_node_heartbeat, ConfigActor, DesiredState, NodeSampler,
    };

    /// A fake Parquet file the checks accept.
    fn parquet() -> Vec<u8> {
        b"PAR1....PAR1".to_vec()
    }

    #[test]
    fn asks_survive_clock_skew_but_not_minutes_in_a_queue() {
        let deadline = 1_000_000;
        assert!(ask_is_current(deadline, deadline - 5_000));
        assert!(
            ask_is_current(deadline, deadline + 30_000),
            "a clock 30 s ahead"
        );
        assert!(ask_is_current(deadline, deadline + ASK_CLOCK_SLACK_MS));
        assert!(!ask_is_current(deadline, deadline + ASK_CLOCK_SLACK_MS + 1));
        assert!(!ask_is_current(i64::MIN, i64::MAX));
    }

    #[tokio::test]
    async fn answers_queued_before_the_deadline_count_after_it() {
        // Asking another node used up the time, so the deadline has passed
        // by the time the answers are read; `early` answered while asking
        // went on and still counts, `late` never answered.
        let (tx, mut rx) = mpsc::unbounded_channel();
        let rows = ObservabilityHotReply::Rows(ObservabilityHotRows {
            tables: vec![ObservabilityHotTable {
                table: "logs".into(),
                parquet: parquet(),
            }],
            skip_keys: vec![],
        });
        let until = tokio::time::Instant::now();
        tx.send(arrival("early", rows.clone(), until))
            .expect("send");
        // `overdue` answered after the deadline, but before anything read
        // the queue: it does not count.
        let after = until + Duration::from_millis(1);
        tx.send(arrival("overdue", rows, after)).expect("send");
        let mut waiting: BTreeSet<String> =
            ["early".into(), "late".into(), "overdue".into()].into();
        let mut out = FanOut::default();
        tokio::time::sleep(Duration::from_millis(5)).await;
        gather(&mut rx, &mut waiting, until, 1024, &mut out).await;
        assert_eq!(rows_from(&out), ["early"]);
        assert_eq!(
            waiting,
            BTreeSet::from(["late".to_string(), "overdue".to_string()])
        );
    }

    #[tokio::test]
    async fn asks_and_answers_run_on_the_asked_node() {
        let _dek = bookclerkd_core::test_support::process_dek_lock().await;
        let (state, library, files) = daemon().await;
        let store = run_store(&state, &library, "aa", Err(PluginError::internal("unused"))).await;
        let me = crate::node_queue::node_id(files.path()).expect("node id");
        let ask = |deadline_unix_ms| NodeMessage::ObservabilityHotAsk {
            request_id: uuid::Uuid::new_v4().to_string(),
            reply_node: me.clone(),
            instance_id: store.instance.clone(),
            request: ObservabilityHotRequest::default(),
            deadline_unix_ms,
        };
        let later = chrono::Utc::now().timestamp_millis() + 60_000;
        // A stopped store, a paged-out answer, rows, and the store's error.
        assert!(run_message(&state, &library, ask(later)).await);
        for answer in [
            Ok(CheckedHotRows::PagedOut { keys: vec![] }),
            Ok(CheckedHotRows::PagedOut {
                keys: vec!["after:0a-1".into()],
            }),
            Ok(CheckedHotRows::Rows {
                tables: vec![],
                skip_keys: vec![],
            }),
            Err(PluginError::unavailable("bucket down")),
        ] {
            *store.hot.lock().unwrap() = Some(answer);
            assert!(run_message(&state, &library, ask(later)).await);
        }
        assert!(
            run_message(&state, &library, ask(0)).await,
            "expired asks are dropped"
        );
        assert!(matches!(
            local_hot_rows(
                &state,
                "no-such-instance",
                ObservabilityHotRequest::default(),
                soon(60_000),
            )
            .await,
            ObservabilityHotReply::Err(_)
        ));
        let answer = NodeMessage::ObservabilityHotAnswer {
            request_id: "nobody-waits".into(),
            node_id: me.clone(),
            reply: ObservabilityHotReply::PagedOut,
        };
        assert!(run_message(&state, &library, answer).await);
        assert!(!run_message(&state, &library, NodeMessage::CatalogAsked {}).await);
        // With no other replica, nothing is asked.
        let out = ask_replicas(
            &state,
            &store.instance,
            ObservabilityHotRequest::default(),
            soon(10),
        )
        .await;
        assert!(out.contributions.is_empty() && out.partial.is_empty());
        let bad = ask_replicas(
            &state,
            "not an instance",
            ObservabilityHotRequest::default(),
            soon(10),
        )
        .await;
        // The replicas of an instance that cannot be parsed cannot be
        // listed: none is asked, and the answer says so.
        assert_eq!(bad.partial.len(), 1, "{:?}", bad.partial);
        assert_eq!(bad.partial[0].node, ANY_NODE);
        assert!(bad.partial[0]
            .reason
            .starts_with("the other replicas could not be listed"));
    }

    #[tokio::test]
    async fn replicas_are_asked_and_the_silent_ones_named() {
        let _dek = bookclerkd_core::test_support::process_dek_lock().await;
        let (state, library, files) = daemon().await;
        let store = run_store(&state, &library, "aa", Err(PluginError::internal("unused"))).await;
        let instance = PluginInstanceId::parse(&store.instance).expect("instance");
        let (answering, silent, broken, older) = (
            "0b6f8e8a-0000-4000-8000-000000000001",
            "0b6f8e8a-0000-4000-8000-000000000002",
            "0b6f8e8a-0000-4000-8000-000000000003",
            "0b6f8e8a-0000-4000-8000-000000000004",
        );
        for node in [answering, silent, broken, older] {
            bookclerk_library::test_support::register_test_node(&library, node).await;
            record_node_heartbeat(&library, node, &NodeSampler::new(files.path()).sample())
                .await
                .expect("heartbeat");
            ensure_plugin_deployment(
                &library,
                &ConfigActor::Operator {
                    id: "operator".into(),
                },
                &instance,
                node,
                DesiredState::Present,
            )
            .await
            .expect("deploy");
        }
        // Three run this node's version; `older` keeps the test version and
        // is left out.
        {
            use sea_orm::ConnectionTrait;
            library
                .db()
                .execute_unprepared(&format!(
                    "UPDATE nodes SET software_version = '{}' \
                     WHERE node_id IN ('{answering}', '{silent}', '{broken}')",
                    env!("CARGO_PKG_VERSION")
                ))
                .await
                .expect("versions");
        }
        // Answer for two nodes as soon as the ask is out (giving up after a
        // few seconds, so a broken ask fails the test rather than hangs it).
        // The request id comes from this test's own ask, read from this
        // test's database, never from the process-wide waiter map that
        // other tests share.
        let asked = library.clone();
        let answers = bookclerk_config::task::spawn(async move {
            let queue = bookclerk_control_plane::node_queue_name(answering);
            for _ in 0..1000 {
                let mut asked_id = None;
                let rows = {
                    use sea_orm::ConnectionTrait;
                    asked
                        .db()
                        .query_all_raw(sea_orm::Statement::from_sql_and_values(
                            sea_orm::DatabaseBackend::Sqlite,
                            "SELECT payload FROM domain_events WHERE queue_name = ?",
                            [queue.clone().into()],
                        ))
                        .await
                        .expect("asks")
                };
                for row in rows {
                    let payload: String = row.try_get("", "payload").expect("payload");
                    if let Ok(NodeMessage::ObservabilityHotAsk { request_id, .. }) =
                        serde_json::from_str(&payload)
                    {
                        asked_id = Some(request_id);
                    }
                }
                if let Some(id) = asked_id.filter(|id| waiters().contains_key(id)) {
                    for (node, reply) in [
                        (
                            answering,
                            ObservabilityHotReply::Rows(ObservabilityHotRows {
                                tables: vec![ObservabilityHotTable {
                                    table: "logs".into(),
                                    parquet: parquet(),
                                }],
                                skip_keys: vec!["logs/k.parquet".into()],
                            }),
                        ),
                        (
                            broken,
                            ObservabilityHotReply::Rows(ObservabilityHotRows {
                                tables: vec![ObservabilityHotTable {
                                    table: "users".into(),
                                    parquet: parquet(),
                                }],
                                skip_keys: vec![],
                            }),
                        ),
                    ] {
                        let waiter = waiters().get(&id).cloned().expect("waiter");
                        waiter
                            .send(arrival(node, reply, tokio::time::Instant::now()))
                            .expect("send");
                    }
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            panic!("no ask went out");
        });
        let request = ObservabilityHotRequest {
            tables: vec!["logs".into()],
            ..ObservabilityHotRequest::default()
        };
        let deadline = Duration::from_millis(500);
        let started = std::time::Instant::now();
        let out = ask_replicas(&state, &store.instance, request.clone(), soon(500)).await;
        // Listing, asking and waiting share the one deadline.
        assert!(started.elapsed() < deadline * 3, "{:?}", started.elapsed());
        answers.await.expect("answers");
        assert_eq!(out.contributions.len(), 1);
        assert_eq!(out.contributions[0].skip_keys, ["logs/k.parquet"]);
        let mut partial: Vec<(String, &str)> = out
            .partial
            .iter()
            .map(|p| {
                let why = if p.reason.contains("did not answer") {
                    "silent"
                } else if p.reason.contains("runs Bookclerk test") {
                    "version"
                } else {
                    "refused"
                };
                (p.node.clone(), why)
            })
            .collect();
        partial.sort();
        assert_eq!(
            partial,
            [
                (silent.to_string(), "silent"),
                (broken.to_string(), "refused"),
                (older.to_string(), "version"),
            ]
        );
        assert_eq!(rows_from(&out), [answering]);

        // With no time left, nobody is waited for: the fan-out returns at
        // once, with no rows.
        let started = std::time::Instant::now();
        let none = ask_replicas(&state, &store.instance, request, soon(0)).await;
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        assert!(none.contributions.is_empty());
    }

    #[tokio::test]
    async fn a_stopping_replica_is_asked_until_it_reports_the_stop() {
        use bookclerk_control_plane::{
            replace_plugin_deployment, upsert_observation, DeploymentObservation, DeploymentReplace,
        };

        let _dek = bookclerkd_core::test_support::process_dek_lock().await;
        let (state, library, files) = daemon().await;
        let store = run_store(&state, &library, "aa", Err(PluginError::internal("unused"))).await;
        let instance = PluginInstanceId::parse(&store.instance).expect("instance");
        let node = "0b6f8e8a-0000-4000-8000-000000000001";
        bookclerk_library::test_support::register_test_node(&library, node).await;
        record_node_heartbeat(&library, node, &NodeSampler::new(files.path()).sample())
            .await
            .expect("heartbeat");
        let operator = ConfigActor::Operator {
            id: "operator".into(),
        };
        let absent = DesiredState::Absent;
        let deployment = ensure_plugin_deployment(&library, &operator, &instance, node, absent)
            .await
            .expect("absent");
        // Sets the desired state of the row at `revision`.
        let deploy = |revision, desired| {
            let (library, operator) = (&library, &operator);
            let id = deployment.deployment_id.clone();
            async move {
                let operation = uuid::Uuid::new_v4().to_string();
                let replaced = replace_plugin_deployment(
                    library, operator, &id, revision, desired, &operation,
                )
                .await
                .expect("replace");
                match replaced {
                    DeploymentReplace::Applied(row) => row.revision,
                    other => panic!("not applied: {other:?}"),
                }
            }
        };
        let replicas = || async {
            let me = "0b6f8e8a-0000-4000-8000-0000000000ff";
            other_replicas(&library, &store.instance, me)
                .await
                .expect("replicas")
                .0
        };
        // Never ran there: nothing to ask.
        assert!(replicas().await.is_empty());
        let revision = deploy(deployment.revision, DesiredState::Present).await;
        assert_eq!(replicas().await, [node]);
        let observe = |status| {
            let seen = DeploymentObservation {
                deployment_id: deployment.deployment_id.clone(),
                node_id: node.into(),
                incarnation: "incarnation".into(),
                status,
                detail: String::new(),
                applied_config_revision: None,
                observed_at: chrono::Utc::now().to_rfc3339(),
            };
            let library = &library;
            async move { upsert_observation(library, &seen).await }
        };
        observe(DeploymentStatus::Healthy).await.expect("healthy");
        // Undeployed, but the node has not stopped the store yet.
        deploy(revision, absent).await;
        assert_eq!(replicas().await, [node], "its rows are still in memory");
        observe(DeploymentStatus::Retired).await.expect("retired");
        assert!(replicas().await.is_empty(), "stopped, its rows are written");
    }

    /// The instant `ms` milliseconds from now.
    fn soon(ms: u64) -> tokio::time::Instant {
        tokio::time::Instant::now() + Duration::from_millis(ms)
    }
}
