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
//! this branch after dropping what the branch confirmed. Both check the
//! branch's trust again once their work is done, and refuse and forget
//! the link when a revocation or leave finished meanwhile.
//!
//! A library card's clerk exchanges the same records on the clerk socket
//! (`person.push` and `person.pull` there, `clerk_push` and
//! `clerk_pull`), for the card's person, over one link per clerk
//! install (`clerk:<user>:<clerk>`), in pages that fit the clerk socket's
//! frames. A card's link unused for 30 days is let go.
//!
//! [`spawn_person_changes`] turns local changes into records as they
//! commit and wakes the branches of the person's links.

use std::sync::Arc;

use bookclerk_library::commit_signal::{self, CommitTopic};
use bookclerk_library::control_plane::{load_library_row, trusted_branch_owner};
use bookclerk_library::LibraryStore;
use bookclerk_node_proto::{
    person_records_problem, Body, ClerkSocketError, Frame, LibraryFrame, PersonRecord,
    MAX_CLERK_PERSON_BYTES,
};
use tracing::Instrument as _;

use super::work::{error, HostContext};

/// The person link a branch node's records go over.
#[doc(hidden)]
pub fn node_link(node_id: &str) -> String {
    format!("node:{node_id}")
}

/// Wall-clock milliseconds since the Unix epoch.
#[doc(hidden)]
pub fn now_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0)
}

/// This library's id, the origin of the versions it writes.
#[doc(hidden)]
pub async fn origin(library: &LibraryStore) -> bookclerk_library::Result<String> {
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
        return refuse(library, host, id).await;
    };
    if let Some(problem) = person_records_problem(records, now_ms()) {
        return Ok(error(id, "invalid", problem));
    }
    let link = node_link(&host.node_id);
    let work = async {
        library.bind_person_link(&link, owner).await?;
        // Local writes become records first, so a pushed record replaces
        // one only when it is newer than the write.
        library
            .materialize_person_changes(&origin(library).await?, now_ms())
            .await?;
        let receipt = library
            .receive_person_records(&link, owner, records)
            .await?;
        // The records are stored; writing them into their tables can wait
        // for the next pass if it fails now.
        if let Err(err) = library.apply_pending_person_records(Some(owner)).await {
            tracing::warn!(
                node_id = %host.node_id,
                error = %err,
                "could not apply a branch's person records yet"
            );
        }
        Ok::<_, bookclerk_library::LibraryError>(receipt)
    }
    .await;
    // Checked whether the work went through or not: a failed frame may
    // still have bound the link again.
    if !still_trusted(library, host, owner, &link).await? {
        return Ok(error(id, "refused", "not_a_branch"));
    }
    let receipt = work?;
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
        return refuse(library, host, id).await;
    };
    let link = node_link(&host.node_id);
    let work = async {
        library.bind_person_link(&link, owner).await?;
        // A record that waited for its book is written once the book is
        // here; a pull is the branch's regular visit.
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
        library.person_outbox_page(&link, after).await
    }
    .await;
    // Checked whether the work went through or not, as for a push.
    if !still_trusted(library, host, owner, &link).await? {
        return Ok(error(id, "refused", "not_a_branch"));
    }
    let page = work?;
    Ok(Frame::new(
        id,
        Body::PersonRecords {
            records: page.records,
            next: page.next,
            more: page.more,
        },
    ))
}

/// The person link a library card's clerk exchanges records over: one per
/// person and clerk install, so each clerk keeps its own queue.
#[doc(hidden)]
pub fn clerk_link(user_id: i64, clerk: &str) -> String {
    format!("clerk:{user_id}:{clerk}")
}

/// `person.push` on the clerk socket: records of the card's person's own
/// state, stored as a branch's are ([`push`]).
///
/// # Arguments
///
/// * `library` - The library snapshot the card was checked in.
/// * `person` - The card's person.
/// * `clerk` - The clerk install, already a well-formed id.
/// * `records` - The records.
pub(super) async fn clerk_push(
    library: &LibraryStore,
    person: i64,
    clerk: &str,
    records: &[PersonRecord],
) -> LibraryFrame {
    if person_records_problem(records, now_ms()).is_some() {
        return LibraryFrame::Error {
            code: ClerkSocketError::Refused,
        };
    }
    let link = clerk_link(person, clerk);
    let work = async {
        library.bind_person_link(&link, person).await?;
        library.touch_person_link(&link, chrono::Utc::now()).await?;
        library
            .materialize_person_changes(&origin(library).await?, now_ms())
            .await?;
        let receipt = library
            .receive_person_records(&link, person, records)
            .await?;
        if let Err(err) = library.apply_pending_person_records(Some(person)).await {
            tracing::warn!(error = %err, "could not apply a clerk's person records yet");
        }
        Ok::<_, bookclerk_library::LibraryError>(receipt)
    }
    .await;
    match work {
        Ok(receipt) => LibraryFrame::PersonApplied {
            applied: receipt.applied,
            stale: receipt.stale,
        },
        Err(err) => {
            tracing::warn!(error = %err, "could not store a clerk's person records");
            LibraryFrame::Error {
                code: ClerkSocketError::Unavailable,
            }
        }
    }
}

/// `person.pull` on the clerk socket: the card's person's records waiting
/// for this clerk, after dropping those up to `cursor`, in pages small
/// enough for the clerk socket.
///
/// # Arguments
///
/// * `library` - The library snapshot the card was checked in.
/// * `person` - The card's person.
/// * `clerk` - The clerk install, already a well-formed id.
/// * `cursor` - What the clerk last stored.
pub(super) async fn clerk_pull(
    library: &LibraryStore,
    person: i64,
    clerk: &str,
    cursor: u64,
) -> LibraryFrame {
    let link = clerk_link(person, clerk);
    let work = async {
        library.bind_person_link(&link, person).await?;
        library.touch_person_link(&link, chrono::Utc::now()).await?;
        // A clerk pulling from the start holds nothing yet: it may be a
        // new patron link on the link an earlier patron of its branch
        // used, who took what was queued then. Queued here, at its own
        // first pull, so only it can confirm them.
        if cursor == 0 {
            library.replay_person_link(&link, person).await?;
        }
        if let Err(err) = library.apply_pending_person_records(Some(person)).await {
            tracing::warn!(error = %err, "could not apply a clerk's person records yet");
        }
        library
            .materialize_person_changes(&origin(library).await?, now_ms())
            .await?;
        library
            .person_outbox_page_within(&link, cursor, MAX_CLERK_PERSON_BYTES)
            .await
    }
    .await;
    match work {
        Ok(page) => LibraryFrame::PersonRecords {
            records: page.records,
            cursor: page.next,
            more: page.more,
        },
        Err(err) => {
            tracing::warn!(error = %err, "could not read a clerk's person records");
            LibraryFrame::Error {
                code: ClerkSocketError::Unavailable,
            }
        }
    }
}

/// Refuses a frame from a node this library does not trust, and forgets
/// any person link it still has: one a frame that raced a revocation and
/// then failed may have left behind.
///
/// # Errors
///
/// Returns the database error.
async fn refuse(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
) -> bookclerk_library::Result<Frame> {
    library
        .forget_person_link(&node_link(&host.node_id))
        .await?;
    Ok(error(id, "refused", "not_a_branch"))
}

/// Checks the branch's trust again once a frame's work is done: a
/// revocation or leave that finished while the frame ran may have
/// forgotten the link before this frame bound it again. When the branch
/// is no longer trusted (or now belongs to someone else), the binding is
/// forgotten again here and the frame is refused, so nothing goes back to
/// the branch and nothing it sent stays.
///
/// # Errors
///
/// Returns the database error.
async fn still_trusted(
    library: &LibraryStore,
    host: &HostContext,
    owner: i64,
    link: &str,
) -> bookclerk_library::Result<bool> {
    if trusted_branch_owner(library, &host.node_id).await? == Some(owner) {
        return Ok(true);
    }
    library.forget_person_link(link).await?;
    Ok(false)
}

/// Between passes of [`spawn_person_changes`], in case a signal was missed.
#[doc(hidden)]
pub const PERSON_CHANGES_POLL: std::time::Duration = std::time::Duration::from_secs(300);

/// Turns this install's change markers into records whenever a person's
/// state changes here (the `person` commit topic), and wakes the branches
/// of that person's links, so a connected branch pulls the change within
/// seconds instead of on its next poll. A branch's own link to its library
/// is kept in step by its person sync; this covers the branches that
/// joined this install.
#[doc(hidden)]
pub fn spawn_person_changes(state: Arc<crate::api::AppState>) {
    bookclerk_config::task::spawn_service("person_changes", async move {
        let mut commits = commit_signal::subscribe(CommitTopic::Person);
        loop {
            commits.mark_seen();
            let library = state.library.read().await.clone();
            let pass = async {
                // One page of markers per pass: dropping them signals the
                // topic again, so the next page follows at once, and a pass
                // that finds none writes nothing and signals nothing.
                let origin = origin(&library).await?;
                library
                    .materialize_person_changes(&origin, now_ms())
                    .await?;
                // Once a day per link every record is queued again, and
                // removals past their keep time are dropped; both read
                // one indexed page and write nothing when nothing is due.
                let now = chrono::Utc::now();
                library.reconcile_person_links(now).await?;
                // A library card unused for a month is let go; it is
                // bound again when its clerk comes back.
                library.retire_idle_person_links("clerk:", now).await?;
                library.sweep_person_tombstones(now).await
            };
            if let Err(err) = pass
                .instrument(bookclerk_config::task::pass_span("person_changes"))
                .await
            {
                tracing::warn!(error = %err, "could not turn person changes into records");
            }
            tokio::select! {
                () = commits.changed() => {}
                () = tokio::time::sleep(PERSON_CHANGES_POLL) => {}
            }
        }
    });
}
