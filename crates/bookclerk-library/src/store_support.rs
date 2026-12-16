//! Low-level helpers the store and the control plane share.
//!
//! These sit below both: the store's own modules call them, and
//! `bookclerk-control-plane` reaches them through this module. Nothing here
//! names a control-plane item.
//!
//! - [`batch`]: canonical host batch builders.
//! - [`live`]: the live socket's topic counters and the bumps every write
//!   to a live table carries.
//! - [`artifacts`]: plugin archives stored in the library database.
//! - [`leases`]: library-wide leases for singleton duties.
//! - [`node_queue`]: messages on each node's `node.<id>` queue.
//! - [`paging`]: reads sized to the database plugin's advertised limits.
//! - [`json`]: strict object reads and cell-sized JSON pieces.
//! - [`window_snapshot`]: the cached merge of linked libraries' books.

pub mod artifacts;
pub mod batch {
    //! Canonical SQL batches for control-plane writes.
    //!
    //! The statement builders live in `bookclerk_library_schema::batch`; this
    //! module re-exports them beside the store entry point.

    use bookclerk_plugin_abi::{ExecuteReply, ExecuteRequest};

    pub use bookclerk_library_schema::batch::*;

    use crate::error::Result;
    use crate::store::LibraryStore;

    /// Runs one host-authored canonical batch as a single transaction.
    ///
    /// Production stores send the stamped envelope through [`crate::TypedAtomicExec`].
    /// In-process tests execute it on the opened connection.
    ///
    /// # Errors
    ///
    /// Returns an error when typecheck, transport, or the engine rejects the batch.
    pub async fn execute_host_batch(
        store: &LibraryStore,
        req: ExecuteRequest,
    ) -> Result<ExecuteReply> {
        store.execute_host_batch(req).await
    }
}
pub mod json;
pub mod leases;
pub mod live;
pub mod node_queue;
pub mod paging;
pub mod window_snapshot;

pub use artifacts::chunk_bytes;
pub use live::{
    bump, bump_if_any, bump_if_stamped, bump_on, changed_topics, committed_topic_counter,
    exec_bumped_via, live_revisions, read_topic_counter, sea_exec, sea_probe, Bump, LiveRevision,
    LiveRevisions, LiveTopic,
};
pub use paging::{
    identifiers_of, read_paged, read_shrinking, read_shrinking_with_tail, result_page,
};
