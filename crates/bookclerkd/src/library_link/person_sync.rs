//! On a branch: keeping its Owner's own state in step with the library it
//! joined (`docs/adr/person-state.md`).
//!
//! One [`PersonSync`] runs beside each link's client, for the person the
//! link is bound to (the Owner who ran the join,
//! [`LibraryLink::person_user_id`](bookclerk_library::control_plane::LibraryLink::person_user_id)).
//! On every welcomed connection, when this install commits a change to a
//! person's state or a record waiting to go out (the `person` commit
//! topic, local or heard from another node of this library), on each
//! `person.changed` wake, and every [`PERSON_POLL`], it:
//!
//! 1. turns this install's change markers into records and pushes the
//!    records waiting for this link (`person.push`), a page at a time,
//!    confirming each page once the library stored it;
//! 2. pulls the records the library has for this branch (`person.pull`),
//!    stores the newer ones, and writes them into the person's tables,
//!    then confirms the page with the next pull.
//!
//! Records the library sends are forwarded onward to this install's other
//! links (its own branches, other libraries it joined) only when they were
//! newer than what it held, so a copy that changes nothing stops here.

use std::time::Duration;

use anyhow::Context as _;
use bookclerk_library::commit_signal::{self, CommitTopic};
use bookclerk_library::control_plane::load_library_link;
use bookclerk_library::LibraryStore;
use bookclerk_node_client::HostClientHandle;
use tokio::sync::{broadcast, watch};

use crate::node_api::host_person::{now_ms, origin};

/// Between passes while connected, in case a signal or wake was missed.
pub const PERSON_POLL: Duration = Duration::from_secs(300);

/// Most pages pushed or pulled in one pass, so one pass ends even when the
/// other side keeps writing.
const MAX_PAGES_PER_PASS: usize = 20;

/// The person link of a branch's link to the library `library_id`.
pub fn library_link(library_id: &str) -> String {
    format!("library:{library_id}")
}

/// Keeps one link's person in step.
pub struct PersonSync {
    /// This install's library.
    pub library: LibraryStore,
    /// The library this link joined.
    pub library_id: String,
    /// The link's client.
    pub handle: HostClientHandle,
}

impl PersonSync {
    /// Runs passes until `shutdown` turns true.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let mut connections = self.handle.connections();
        let mut wakes = self.handle.subscribe_wakes();
        let mut commits = commit_signal::subscribe(CommitTopic::Person);
        loop {
            if *shutdown.borrow() {
                return;
            }
            if self.handle.is_connected() {
                commits.mark_seen();
                match self.sync_once().await {
                    Ok((0, 0)) => {}
                    Ok((pushed, pulled)) => tracing::debug!(
                        library_id = %self.library_id,
                        pushed,
                        pulled,
                        "kept the person's state in step with the library"
                    ),
                    Err(err) => tracing::warn!(
                        library_id = %self.library_id,
                        error = %err,
                        "could not keep the person's state in step; retrying later"
                    ),
                }
            }
            let poll = tokio::time::sleep(PERSON_POLL);
            tokio::pin!(poll);
            loop {
                tokio::select! {
                    changed = shutdown.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        break;
                    }
                    changed = connections.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        break;
                    }
                    () = commits.changed() => break,
                    wake = wakes.recv() => match wake {
                        Ok(message) if is_person_changed(&message) => break,
                        Ok(_) => {}
                        Err(broadcast::error::RecvError::Lagged(_)) => break,
                        Err(broadcast::error::RecvError::Closed) => return,
                    },
                    () = &mut poll => break,
                }
            }
        }
    }

    /// One push and one pull.
    ///
    /// # Returns
    ///
    /// How many records were pushed and how many pulled.
    ///
    /// # Errors
    ///
    /// Returns an error when the library cannot be reached or refuses, or
    /// a local read or write fails.
    pub async fn sync_once(&self) -> anyhow::Result<(usize, usize)> {
        let link_id = library_link(&self.library_id);
        // A join that replaced the link minted another node: this client
        // is about to stop, and must not carry the new person's state.
        let active = load_library_link(&self.library, &self.library_id)
            .await?
            .filter(|link| link.is_active() && link.remote_node_id == self.handle.node_id())
            .and_then(|link| link.person_user_id);
        let Some(person) = active else {
            // Nothing to exchange; a binding an earlier pass left (one a
            // leave raced, then a failure stopped) goes now.
            self.library
                .forget_person_link(&link_id)
                .await
                .context("forgetting a link that ended")?;
            return Ok((0, 0));
        };
        let work = async {
            self.library
                .bind_person_link(&link_id, person)
                .await
                .context("binding the link's person")?;
            let origin = origin(&self.library).await?;
            let mut pushed = 0;
            let mut acked = 0;
            for _ in 0..MAX_PAGES_PER_PASS {
                self.library
                    .materialize_person_changes(&origin, now_ms())
                    .await
                    .context("reading the person's changes")?;
                let page = self.library.person_outbox_page(&link_id, acked).await?;
                if page.records.is_empty() {
                    if page.next > acked {
                        // Only rows whose records are gone: confirm them.
                        self.library.person_outbox_page(&link_id, page.next).await?;
                    }
                    if !page.more {
                        break;
                    }
                    acked = page.next;
                    continue;
                }
                pushed += page.records.len();
                self.handle
                    .person_push(page.records)
                    .await
                    .map_err(|err| anyhow::anyhow!("person.push: {err:?}"))?;
                acked = page.next;
                if !page.more {
                    self.library.person_outbox_page(&link_id, acked).await?;
                    break;
                }
            }
            let mut pulled = 0;
            let mut after = self
                .library
                .person_link(&link_id)
                .await?
                .map_or(0, |link| link.pulled_after);
            for _ in 0..MAX_PAGES_PER_PASS {
                let (records, next, more) = self
                    .handle
                    .person_pull(after, now_ms())
                    .await
                    .map_err(|err| anyhow::anyhow!("person.pull: {err:?}"))?;
                if !records.is_empty() {
                    pulled += records.len();
                    // Writes made since the push become records first, so a
                    // pulled record replaces one only when it is newer.
                    self.library
                        .materialize_person_changes(&origin, now_ms())
                        .await
                        .context("reading the person's changes")?;
                    self.library
                        .receive_person_records(&link_id, person, &records)
                        .await
                        .context("storing the library's person records")?;
                }
                if next != after {
                    self.library.set_person_pulled(&link_id, next).await?;
                    after = next;
                }
                if !more {
                    break;
                }
            }
            // Every pass, so a record that waited for its book is written once
            // a scan or catalog fill brought the book here.
            self.library
                .apply_pending_person_records(Some(person))
                .await
                .context("writing the library's person records")?;
            Ok::<_, anyhow::Error>((pushed, pulled))
        }
        .await;
        // A leave that finished during the pass forgot the link before
        // this pass bound it again or stored what it pulled: forget it
        // again, whether the pass went through or failed.
        let cleanup = async {
            let still = load_library_link(&self.library, &self.library_id)
                .await?
                .filter(|now| {
                    now.is_active()
                        && now.person_user_id == Some(person)
                        && now.remote_node_id == self.handle.node_id()
                });
            if still.is_none() {
                self.library
                    .forget_person_link(&link_id)
                    .await
                    .context("forgetting a link that ended during the pass")?;
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        // The pass's own error comes first; a failed cleanup is retried by
        // the next pass, which forgets a link that is no longer active.
        let counts = work?;
        cleanup?;
        Ok(counts)
    }
}

/// True for a `person.changed` wake.
fn is_person_changed(message: &serde_json::Value) -> bool {
    message.get("type").and_then(serde_json::Value::as_str) == Some("person.changed")
}

#[cfg(test)]
#[path = "person_sync_tests.rs"]
mod tests;
