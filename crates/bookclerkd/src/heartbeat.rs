//! This node's periodic heartbeat into `node_status`.
//!
//! Every [`NODE_HEARTBEAT_INTERVAL`] the daemon samples detected capacity and
//! measured use, and the library adds this node's budget (`node.runtime`),
//! the reservations of its running guests, and the availability average.
//! Other nodes and the placement scheduler read the row from the shared
//! database; nodes never contact each other.
//!
//! Each beat also re-reads the image caches' retention limits (`core.cache`
//! and this node's override) and hands them to the cover service. When it
//! says a sweep is due, the beat queues a `cache_sweep` job pinned to this
//! node (see [`crate::cache_jobs`]). The row carries what the caches hold,
//! their budget and when they were last swept.
//!
//! The recorded row also sets how many job slots this machine has for the
//! libraries it is a branch of ([`crate::library_link::capacity`]).
//!
//! A beat is written only while this node's `nodes` row exists. A shared
//! node removed from the library while it was cut off from the database
//! (`control_plane::remove_shared_node` refuses a live one) would
//! otherwise come back as a status row with no node, deployments or
//! subscriber registrations behind it, serving while missing from
//! library administration. Instead each beat logs an error saying the node
//! was removed, and the node writes no status and queues none of the
//! node-pinned work a beat queues, until it is stopped, or restarted, which
//! registers it again. The status write is what refuses while the row is
//! gone (it checks the row in the same batch), so no read before it is
//! needed and a removal that lands at any point leaves nothing behind. The
//! image caches are still kept within their limits.
//!
//! The beat keeps its database requests few, since every node sends them
//! every interval: the cache limits and the node's runtime document are
//! read through the control-plane document cache, and the node-pinned
//! checks that queue work run on one beat in [`HOUSEKEEPING_EVERY`].

use std::sync::Arc;
use tracing::Instrument as _;

use bookclerk_control_plane::{
    load_cache_settings_cached, load_node, load_node_runtime_cached, load_or_create_node_identity,
    record_node_heartbeat, NodeRuntimeSettingsV1, NodeSampler, NodeStatus, NODE_HEARTBEAT_INTERVAL,
};
use bookclerk_library::{LibraryError, LibraryStore};
use tracing::warn;

use crate::api::AppState;

/// The node-pinned housekeeping checks (a missing search or library index,
/// failed taste-row refreshes, unprobed audio files) run on one beat in
/// this many. Each is a database read that almost always finds nothing,
/// and none of them is urgent: once a minute is soon enough.
const HOUSEKEEPING_EVERY: u32 = 2;

/// Starts the heartbeat loop. The first heartbeat is written at once.
pub fn spawn_heartbeat(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("heartbeat", async move {
        let files_dir = state.config.read().await.paths().files_dir.clone();
        let mut sampler = Some(NodeSampler::new(&files_dir));
        let mut beats = 0u32;
        loop {
            if let Some(taken) = sampler.take() {
                // The first beat after a start does the housekeeping too.
                let housekeeping = beats.is_multiple_of(HOUSEKEEPING_EVERY);
                beats = beats.wrapping_add(1);
                let (back, status) = beat(&state, taken, housekeeping)
                    .instrument(bookclerk_config::task::pass_span("heartbeat"))
                    .await;
                sampler = Some(back);
                if let Err(err) = status {
                    warn!(error = %err, "node heartbeat failed");
                }
            }
            tokio::time::sleep(NODE_HEARTBEAT_INTERVAL).await;
        }
    });
}

/// Samples on a blocking thread, then records the heartbeat; with
/// `housekeeping`, also runs the node-pinned checks that queue work.
async fn beat(
    state: &AppState,
    mut sampler: NodeSampler,
    housekeeping: bool,
) -> (NodeSampler, anyhow::Result<NodeStatus>) {
    let (sampler, mut heartbeat) = match bookclerk_config::task::spawn_blocking(move || {
        let mut heartbeat = sampler.sample();
        heartbeat.gpu_model = bookclerk_plugin_host::gpu::find().map(|gpu| gpu.model_names());
        (sampler, heartbeat)
    })
    .await
    {
        Ok(pair) => pair,
        Err(err) => {
            let files_dir = state.config.read().await.paths().files_dir.clone();
            return (
                NodeSampler::new(&files_dir),
                Err(anyhow::anyhow!("heartbeat sample panicked: {err}")),
            );
        }
    };
    let files_dir = state.config.read().await.paths().files_dir.clone();
    let node_id = match load_or_create_node_identity(&files_dir) {
        Ok(identity) => identity.node_id,
        Err(err) => return (sampler, Err(err.into())),
    };
    let library = state.library_snapshot().await;
    let limits = match cache_limits(&library, &node_id).await {
        Ok(limits) => limits,
        Err(err) => {
            // The disk check and the hourly sweep still run.
            warn!(error = %err, "cache limits unavailable; keeping the previous ones");
            state.covers.limits()
        }
    };
    apply_gpu_switch(&library, &node_id).await;
    let due = state.covers.maintain(limits).await;
    heartbeat.cache = Some(state.covers.usage());
    // The caches are kept within their limits above whether or not this
    // node may still write a beat. The write itself refuses (and logs) when
    // the node was removed, so no separate check reads the row first.
    let status = record_removable_heartbeat(&library, &node_id, &heartbeat).await;
    if due {
        if status.is_ok() {
            // Queued only once this beat is on record, so the requirements
            // sweep never sees the job before it sees its node alive.
            crate::cache_jobs::queue_cache_sweep(state, &node_id).await;
        } else {
            state.covers.sweep_in_background();
        }
    }
    if let Ok(recorded) = &status {
        if housekeeping {
            // Same ordering as the sweep: a node-pinned job only after the beat.
            crate::search_index::queue_rebuild_if_missing(state, &node_id).await;
            crate::library_index::queue_rebuild_if_missing(state).await;
            crate::library_index::refresh_marked_taste_rows(state).await;
            crate::file_probes::queue_file_probe_if_due(state, &node_id).await;
            crate::file_fingerprints::queue_file_fingerprint_if_due(state, &node_id).await;
            crate::transcribe::queue_transcribe_if_due(
                state,
                &node_id,
                recorded.cpu_used_millicores,
                recorded.cpu_millicores,
            )
            .await;
        }
        // The libraries this node is a branch of share what its budget
        // fits now.
        state.capacity.record_status(recorded);
    }
    crate::cache_jobs::sweep_if_overdue(state);
    (sampler, status)
}

/// Refuses a beat for `node_id` when its `nodes` row is gone: it was removed
/// from the library while it was cut off (see the module docs). Logs an
/// error saying so.
///
/// # Errors
///
/// Returns an error when the row is gone, or cannot be read.
async fn refuse_removed_node(library: &LibraryStore, node_id: &str) -> anyhow::Result<()> {
    match load_node(library, node_id).await {
        Ok(_) => Ok(()),
        Err(LibraryError::NotFound(_)) => {
            tracing::error!(
                node_id = %node_id,
                "this node was removed from the library while it was cut off; it writes no \
                 heartbeat and queues no work here. Stop Bookclerk on this machine, or restart \
                 it to register the node again"
            );
            Err(anyhow::anyhow!(
                "node {node_id} was removed from the library"
            ))
        }
        Err(err) => Err(err.into()),
    }
}

/// Records the beat. The write itself refuses while the node's `nodes` row
/// is gone, so a removal that ran between [`refuse_removed_node`] and the
/// write leaves no status row either; that refusal is logged the same way.
///
/// # Errors
///
/// A database failure, or the node was removed (logged as in
/// [`refuse_removed_node`]).
async fn record_removable_heartbeat(
    library: &LibraryStore,
    node_id: &str,
    heartbeat: &bookclerk_control_plane::NodeHeartbeat,
) -> anyhow::Result<NodeStatus> {
    match record_node_heartbeat(library, node_id, heartbeat).await {
        Ok(recorded) => Ok(recorded),
        Err(LibraryError::NotFound(_)) => {
            refuse_removed_node(library, node_id).await?;
            Err(anyhow::anyhow!(
                "node {node_id} was removed from the library"
            ))
        }
        Err(err) => Err(err.into()),
    }
}

/// The image caches' retention limits on `node_id`: the library's
/// `core.cache` document and the node's budget override, each falling back
/// to its defaults when never written.
///
/// # Errors
///
/// A database read failure, or a stored document that is invalid.
pub(crate) async fn cache_limits(
    library: &LibraryStore,
    node_id: &str,
) -> Result<crate::covers::Limits, LibraryError> {
    // Cached: the beat reads both on every beat, and they change rarely
    // (a local write or a node message drops the cached copies).
    let settings = load_cache_settings_cached(library)
        .await?
        .map(|doc| doc.body)
        .unwrap_or_default();
    let node = match load_node_runtime_cached(library, node_id).await {
        Ok(doc) => doc.body,
        Err(LibraryError::NotFound(_)) => NodeRuntimeSettingsV1::new(),
        Err(err) => return Err(err),
    };
    Ok(crate::covers::Limits::from_settings(&settings, &node))
}

/// Tells the plugin host whether this node's operator lets plugins have the
/// graphics card (`gpu` in the node's runtime document), so a change holds
/// for guests started after this beat.
///
/// The document is read through the node's cache, so a change written
/// through another node is seen only once the cached copy (kept up to 60
/// seconds) has expired; a guest started before then can still get the card.
///
/// A node that never wrote the document has the default, on. When the
/// document cannot be read the last known answer stays.
async fn apply_gpu_switch(library: &LibraryStore, node_id: &str) {
    let loaded = load_node_runtime_cached(library, node_id).await;
    if let Some(allowed) = gpu_switch(loaded.map(|doc| doc.body)) {
        bookclerk_plugin_host::gpu::set_node_allows(allowed);
    }
}

/// Reads the graphics card switch out of a look at the node's runtime
/// document.
///
/// # Returns
///
/// The switch, the default (on) for a node that never wrote the document,
/// or `None` when the document could not be read and the last known answer
/// should stay.
fn gpu_switch(loaded: Result<NodeRuntimeSettingsV1, LibraryError>) -> Option<bool> {
    match loaded {
        Ok(node) => Some(node.gpu),
        Err(LibraryError::NotFound(_)) => Some(NodeRuntimeSettingsV1::new().gpu),
        Err(err) => {
            warn!(error = %err, "node runtime settings unavailable; keeping the GPU switch as it was");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use bookclerk_control_plane::{
        update_cache_settings, update_node_runtime, ConfigActor, DEFAULT_CACHE_BUDGET_BYTES,
    };

    use super::*;

    /// A registered node beats; once its `nodes` row is gone (removed while
    /// it was cut off), its beats are refused rather than writing a status
    /// row with no node behind it.
    #[tokio::test]
    async fn a_removed_node_writes_no_heartbeat() {
        use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("sqlite");
        bookclerk_library::apply_host_schema(&db)
            .await
            .expect("schema");
        let store = LibraryStore::from_connection(db);
        let files = tempfile::tempdir().expect("files");
        let session = bookclerk_control_plane::bootstrap_control_plane(
            &store,
            files.path(),
            &files.path().join("cache"),
            None,
            &bookclerk_config::Config::default(),
        )
        .await
        .expect("bootstrap");
        let node_id = session.node.node_id;
        refuse_removed_node(&store, &node_id)
            .await
            .expect("a registered node beats");
        let heartbeat = NodeSampler::new(files.path()).sample();
        record_removable_heartbeat(&store, &node_id, &heartbeat)
            .await
            .expect("a registered node's beat is kept");
        // The beat hands the node's graphics card switch to the plugin
        // host: on by default, also for a node with no document yet.
        apply_gpu_switch(&store, &node_id).await;
        assert!(bookclerk_plugin_host::gpu::node_allows());
        apply_gpu_switch(&store, "a-node-with-no-document").await;
        assert!(bookclerk_plugin_host::gpu::node_allows());
        let mut off = NodeRuntimeSettingsV1::new();
        off.gpu = false;
        assert_eq!(gpu_switch(Ok(off)), Some(false));
        assert_eq!(
            gpu_switch(Err(LibraryError::Other(anyhow::anyhow!(
                "the database is away"
            )))),
            None,
            "an unreadable document changes nothing"
        );
        bookclerk_library::entities::nodes::Entity::delete_many()
            .filter(bookclerk_library::entities::nodes::Column::NodeId.eq(node_id.clone()))
            .exec(store.db())
            .await
            .expect("remove");
        // A removal takes the status row with the node.
        bookclerk_library::entities::node_status::Entity::delete_many()
            .filter(bookclerk_library::entities::node_status::Column::NodeId.eq(node_id.clone()))
            .exec(store.db())
            .await
            .expect("remove status");
        let err = refuse_removed_node(&store, &node_id)
            .await
            .expect_err("a removed node is refused");
        assert!(err.to_string().contains("removed"), "{err}");
        // A removal that lands between the check and the write: the write
        // refuses, and writes no status row back.
        let err = record_removable_heartbeat(&store, &node_id, &heartbeat)
            .await
            .expect_err("a removed node's beat is refused");
        assert!(err.to_string().contains("removed"), "{err}");
        assert!(
            bookclerk_control_plane::load_node_status(&store, &node_id)
                .await
                .expect("status")
                .is_none(),
            "no status row is written back"
        );
    }

    #[tokio::test]
    async fn cache_limits_follow_the_library_document_and_the_node_override() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = bookclerk_plugin_database_sqlite::open(&dir.path().join("library.db"))
            .await
            .expect("open");
        bookclerk_library::apply_host_schema(&db)
            .await
            .expect("schema");
        let store = LibraryStore::from_connection(db);
        let actor = ConfigActor::Operator { id: "test".into() };

        let defaults = cache_limits(&store, "node-a").await.expect("defaults");
        assert_eq!(defaults, crate::covers::Limits::default());
        assert_eq!(defaults.budget, DEFAULT_CACHE_BUDGET_BYTES);

        update_cache_settings(&store, &actor, |body| {
            body.set("cache.unviewed_days", "7")?;
            body.set("cache.budget_bytes", "67108864")
        })
        .await
        .expect("library");
        let library = cache_limits(&store, "node-a").await.expect("library");
        assert_eq!(library.budget, 64 << 20);
        assert_eq!(
            library.unviewed,
            std::time::Duration::from_secs(7 * 24 * 3600)
        );

        update_node_runtime(&store, &actor, "node-a", |runtime| {
            runtime.cache_budget_bytes = Some(32 << 20);
        })
        .await
        .expect("override");
        assert_eq!(
            cache_limits(&store, "node-a").await.expect("node").budget,
            32 << 20
        );
        assert_eq!(
            cache_limits(&store, "node-b").await.expect("other").budget,
            64 << 20,
            "another node keeps the library budget"
        );
    }
}
