//! A branch Owner's own state on this library (`docs/adr/person-state.md`):
//! the records a trusted branch pushes and pulls for the user who owns its
//! node.
//!
//! | Frame | Answer |
//! |---|---|
//! | `person.push` | `person.applied {applied, stale}`, `error {code: "invalid"}` or `error {code: "refused"}` |
//! | `person.pull` | `person.records {records, next, more}` or `error {code: "refused"}` |
//!
//! The person is the authenticated node's owner; records name no user. A
//! pushed batch is checked whole before anything is written; the person's
//! local writes are turned into records first, so a pushed record wins only
//! when it is newer. Each record is stored in its own guarded batch and
//! then written into the person's own tables, so
//! this library's own events and taste counters move. A pull first turns
//! the person's local changes into records, then answers what waits for
//! this branch after dropping what the branch confirmed.

use bookclerk_library::control_plane::{load_library_row, trusted_branch_owner};
use bookclerk_library::LibraryStore;
use bookclerk_node_proto::{person_records_problem, Body, Frame, PersonRecord};

use super::work::{error, HostContext};

/// The person link a branch node's records go over.
pub(crate) fn node_link(node_id: &str) -> String {
    format!("node:{node_id}")
}

/// Wall-clock milliseconds since the Unix epoch.
pub(crate) fn now_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0)
}

/// This library's id, the origin of the versions it writes.
pub(crate) async fn origin(library: &LibraryStore) -> bookclerk_library::Result<String> {
    Ok(load_library_row(library)
        .await?
        .map_or_else(|| "library".to_string(), |row| row.library_id))
}

/// `person.push`.
pub(super) async fn push(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    records: &[PersonRecord],
) -> bookclerk_library::Result<Frame> {
    let Some(owner) = trusted_branch_owner(library, &host.node_id).await? else {
        return Ok(error(id, "refused", "not_a_branch"));
    };
    if let Some(problem) = person_records_problem(records, now_ms()) {
        return Ok(error(id, "invalid", problem));
    }
    let link = node_link(&host.node_id);
    library.bind_person_link(&link, owner).await?;
    // Local writes become records first, so a pushed record replaces one
    // only when it is newer than the write.
    library
        .materialize_person_changes(&origin(library).await?, now_ms())
        .await?;
    let receipt = library
        .receive_person_records(&link, owner, records)
        .await?;
    // The records are stored; writing them into their tables can wait for
    // the next pass if it fails now.
    if let Err(err) = library.apply_pending_person_records(Some(owner)).await {
        tracing::warn!(
            node_id = %host.node_id,
            error = %err,
            "could not apply a branch's person records yet"
        );
    }
    tracing::debug!(
        node_id = %host.node_id,
        applied = receipt.applied,
        stale = receipt.stale,
        "stored a branch's person records"
    );
    Ok(Frame::new(
        id,
        Body::PersonApplied {
            applied: receipt.applied,
            stale: receipt.stale,
        },
    ))
}

/// `person.pull`.
pub(super) async fn pull(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    after: u64,
) -> bookclerk_library::Result<Frame> {
    let Some(owner) = trusted_branch_owner(library, &host.node_id).await? else {
        return Ok(error(id, "refused", "not_a_branch"));
    };
    let link = node_link(&host.node_id);
    library.bind_person_link(&link, owner).await?;
    // A record that waited for its book is written once the book is here;
    // a pull is the branch's regular visit.
    if let Err(err) = library.apply_pending_person_records(Some(owner)).await {
        tracing::warn!(
            node_id = %host.node_id,
            error = %err,
            "could not apply a branch's person records yet"
        );
    }
    library
        .materialize_person_changes(&origin(library).await?, now_ms())
        .await?;
    let page = library.person_outbox_page(&link, after).await?;
    Ok(Frame::new(
        id,
        Body::PersonRecords {
            records: page.records,
            next: page.next,
            more: page.more,
        },
    ))
}
