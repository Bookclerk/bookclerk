//! Per-node queues (`node.<node_id>`) that wake node subsystems.
//!
//! Every write that changes what a node should run publishes one small JSON
//! message onto that node's queue on the outbox: a deployment write goes to
//! the deployment's node, a configuration document write goes to every
//! registered node. The daemon registers itself as the only consumer of its
//! own queue and wakes the deployment and configuration reconcilers on each
//! delivery instead of re-reading the database on a fixed tick. Any process
//! that writes (the CLI included) is a producer only; consuming is the
//! daemon's job.
//!
//! Messages are wakeups, not state: a reconciler always re-reads the
//! authoritative rows, so a lost or duplicated message costs at most one
//! extra pass, and a slow backstop pass covers a node whose catalog row was
//! not live when the message was dispatched.

use serde::{Deserialize, Serialize};

use sea_orm::EntityTrait;

use crate::entities::nodes;
use crate::error::{LibraryError, Result};
use crate::models::{is_valid_queue_name, PublishDomainEventSpec, NODE_QUEUE_PREFIX};
use crate::LibraryStore;

/// Catalog `plugin_id` prefix of a node's own consumer (`node:<node_id>`).
pub const NODE_CONSUMER_PREFIX: &str = "node:";

/// One message on a `node.<node_id>` queue. The body is the JSON of this
/// enum (`{"type": "deployment.changed", ...}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum NodeMessage {
    /// A deployment targeting this node was created, replaced, or deleted.
    #[serde(rename = "deployment.changed", rename_all = "camelCase")]
    DeploymentChanged {
        /// Deployment row id.
        deployment_id: String,
        /// Instance the deployment runs.
        plugin_instance_id: String,
        /// `present`, `absent`, or `deleted`.
        desired: String,
        /// Revision after the write (0 for a delete).
        revision: i64,
    },
    /// The active version of a plugin moved (install, update, rollback,
    /// uninstall) or its consent grant changed.
    #[serde(rename = "install.changed", rename_all = "camelCase")]
    InstallChanged {
        /// Canonical plugin key.
        plugin_key: String,
        /// Active version; empty when the pointer was cleared.
        version: String,
        /// Pointer revision (0 for a grant change or a clear).
        revision: i64,
    },
    /// Placement intent, or a fact it depends on, changed: an instance's
    /// replicas or constraints, or a node's labels. Only the node holding
    /// the scheduler lease acts on it; every other node ignores it.
    #[serde(rename = "placement.changed", rename_all = "camelCase")]
    PlacementChanged {
        /// `instance:<id>` or `node:<id>`.
        subject: String,
        /// Placement revision (0 for a node label change or a delete).
        revision: i64,
    },
    /// A configuration document changed (library settings or an instance
    /// document).
    #[serde(rename = "configuration.changed", rename_all = "camelCase")]
    ConfigurationChanged {
        /// Document scope type.
        scope_type: String,
        /// Document scope id.
        scope_id: String,
        /// Document namespace.
        namespace: String,
        /// Revision after the write.
        revision: i64,
    },
    /// A branch node's credential was revoked. The node holding that host's
    /// connection closes it; every claim, renew, and upload re-reads
    /// `node_credentials.revoked_at` as well, so a lost message does not
    /// keep the host connected to work.
    #[serde(rename = "node.revoked", rename_all = "camelCase")]
    NodeRevoked {
        /// Revoked branch node.
        node_id: String,
    },
    /// Catalog questions wait for this branch
    /// (`control_plane::catalog_lookup`). The branch pulls them with
    /// `catalog.questions`; the message itself carries none.
    #[serde(rename = "catalog.asked", rename_all = "camelCase")]
    CatalogAsked {},
    /// Interlibrary requests wait for this branch
    /// (`control_plane::branch_requests`). The branch claims them with
    /// `requests.claim`; the message itself carries none.
    #[serde(rename = "requests.queued", rename_all = "camelCase")]
    RequestsQueued {},
    /// Another shared node runs a query over its observability store and
    /// asks this node's replica of the store for the rows it holds in
    /// memory. The node answers with [`NodeMessage::ObservabilityHotAnswer`]
    /// on `reply_node`'s queue. The asker stops waiting at its deadline;
    /// the answering node still takes an ask until a minute past it by its
    /// own clock (clocks disagree), so it may run the store, and page rows
    /// out, for an asker that is no longer waiting.
    #[serde(rename = "observability.hot_ask", rename_all = "camelCase")]
    ObservabilityHotAsk {
        /// Matches the answer to the query waiting for it.
        request_id: String,
        /// The node whose queue takes the answer.
        reply_node: String,
        /// The store's plugin instance.
        instance_id: String,
        /// The ask itself: tables, range and byte cap.
        request: bookclerk_plugin_abi::ObservabilityHotRequest,
        /// When the asking query stops waiting, in milliseconds since the
        /// Unix epoch.
        deadline_unix_ms: i64,
    },
    /// The answer to an [`NodeMessage::ObservabilityHotAsk`]: the rows the
    /// store held, `pagedOut` (it wrote them to its files instead) or why
    /// it could not answer. The asking node checks it again
    /// (`bookclerk_plugin_abi::observability::checked_hot_rows`).
    #[serde(rename = "observability.hot_answer", rename_all = "camelCase")]
    ObservabilityHotAnswer {
        /// The ask's `request_id`.
        request_id: String,
        /// The node that answers.
        node_id: String,
        /// The store's answer.
        reply: bookclerk_plugin_abi::ObservabilityHotReply,
    },
    /// Records of the branch owner's own state wait for this branch
    /// (`store::person_records`). The branch pulls them with
    /// `person.pull`; the message itself carries none.
    #[serde(rename = "person.changed", rename_all = "camelCase")]
    PersonChanged {},
}

impl NodeMessage {
    /// Stable dedup key: a retried write that commits the same revision does
    /// not publish twice.
    fn dedup_key(&self) -> String {
        match self {
            Self::DeploymentChanged {
                deployment_id,
                desired,
                revision,
                ..
            } => format!("deployment.changed:{deployment_id}:{desired}:{revision}"),
            Self::ConfigurationChanged {
                scope_type,
                scope_id,
                namespace,
                revision,
            } => format!("configuration.changed:{scope_type}:{scope_id}:{namespace}:{revision}"),
            Self::NodeRevoked { node_id } => format!("node.revoked:{node_id}"),
            // Each ask is its own wakeup; the branch pulls whatever waits.
            Self::CatalogAsked {} => format!("catalog.asked:{}", uuid::Uuid::new_v4()),
            // Each request is its own wakeup; the branch claims whatever
            // waits.
            Self::RequestsQueued {} => format!("requests.queued:{}", uuid::Uuid::new_v4()),
            Self::ObservabilityHotAsk { request_id, .. } => {
                format!("observability.hot_ask:{request_id}")
            }
            Self::ObservabilityHotAnswer {
                request_id,
                node_id,
                ..
            } => format!("observability.hot_answer:{request_id}:{node_id}"),
            // Each change is its own wakeup; the branch pulls whatever
            // waits.
            Self::PersonChanged {} => format!("person.changed:{}", uuid::Uuid::new_v4()),
            Self::PlacementChanged { subject, revision } => format!(
                "placement.changed:{subject}:{revision}:{}",
                uuid::Uuid::new_v4()
            ),
            // Grant approvals and clears carry revision 0; a fresh id keeps
            // each one a distinct wakeup.
            Self::InstallChanged {
                plugin_key,
                version,
                revision,
            } => format!(
                "install.changed:{plugin_key}:{version}:{revision}:{}",
                uuid::Uuid::new_v4()
            ),
        }
    }
}

/// Queue a node consumes: `node.<node_id>`. Registration accepts only node
/// ids for which this is a valid queue name ([`is_valid_node_id`]).
#[must_use]
pub fn node_queue_name(node_id: &str) -> String {
    format!("{NODE_QUEUE_PREFIX}{node_id}")
}

/// True when `node_id` can name a node: `node.<node_id>` is a valid queue
/// name. Minted ids are lowercase UUIDs, which always qualify.
#[must_use]
pub fn is_valid_node_id(node_id: &str) -> bool {
    !node_id.is_empty() && is_valid_queue_name(&node_queue_name(node_id))
}

/// Catalog id of a node's own consumer (`node:<node_id>`).
#[must_use]
pub fn node_consumer_id(node_id: &str) -> String {
    format!("{NODE_CONSUMER_PREFIX}{node_id}")
}

/// True when a catalog / delivery `plugin_id` is a node consumer rather than
/// a plugin.
#[must_use]
pub fn is_node_consumer_id(plugin_id: &str) -> bool {
    plugin_id.starts_with(NODE_CONSUMER_PREFIX)
}

/// Publishes `message` onto `node.<node_id>`.
///
/// # Errors
///
/// Returns an error when the outbox insert fails.
pub async fn publish_node_message(
    store: &LibraryStore,
    node_id: &str,
    message: &NodeMessage,
) -> Result<()> {
    let payload = serde_json::to_string(message).map_err(|err| {
        crate::error::LibraryError::Other(anyhow::anyhow!("node message encode: {err}"))
    })?;
    store
        .publish_domain_event(PublishDomainEventSpec {
            schema_version: 1,
            dedup_key: message.dedup_key(),
            payload,
            queue_name: node_queue_name(node_id),
            ..PublishDomainEventSpec::default()
        })
        .await?;
    Ok(())
}

/// Publishes `message` onto every registered node's queue.
///
/// # Errors
///
/// Returns an error when the node list or an outbox insert fails.
pub async fn publish_to_all_nodes(store: &LibraryStore, message: &NodeMessage) -> Result<()> {
    for node_id in list_node_ids(store).await? {
        publish_node_message(store, &node_id, message).await?;
    }
    Ok(())
}

/// Best-effort wakeup after a committed write: a failure is logged, never
/// returned, because the write itself already succeeded and the
/// reconciler's backstop pass picks the change up anyway.
pub async fn notify_node(store: &LibraryStore, node_id: &str, message: NodeMessage) {
    if let Err(err) = publish_node_message(store, node_id, &message).await {
        tracing::warn!(node_id, error = %err, "node queue wakeup publish failed");
    }
}

/// Best-effort wakeup of every node after a committed write.
pub async fn notify_all_nodes(store: &LibraryStore, message: NodeMessage) {
    if let Err(err) = publish_to_all_nodes(store, &message).await {
        tracing::warn!(error = %err, "node queue wakeup publish failed");
    }
}

/// The `account_shares.peer` of a branch node this library sent accounts to.
#[must_use]
pub fn node_peer(node_id: &str) -> String {
    format!("node:{node_id}")
}

/// Lists node ids, sorted.
///
/// # Errors
///
/// Returns an error when the read fails.
pub async fn list_node_ids(store: &LibraryStore) -> Result<Vec<String>> {
    let rows = nodes::Entity::find()
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    let mut ids: Vec<String> = rows.into_iter().map(|row| row.node_id).collect();
    ids.sort();
    Ok(ids)
}
