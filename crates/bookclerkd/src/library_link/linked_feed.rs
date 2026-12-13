//! On a branch: trading Discover feeds for its Owner with the library it
//! joined (`docs/adr/person-state.md`, *Linked recommendations*).
//!
//! One [`LinkedFeedSync`] runs beside each link's client. While connected,
//! at most once every [`LINKED_FEED_EVERY`] it sends the Owner's stored
//! feed here (`discover.feed`, [`bookclerk_discover::linked_feed_for`]) and
//! stores the library's answer as the Owner's candidates
//! ([`LibraryStore::store_linked_cards`]), then queues the Owner's ranking
//! so the library's picks join this branch's shelves, ordered by this
//! branch's own profile. The library learns this branch's picks from the
//! same frame, since it cannot call the branch.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use bookclerk_library::control_plane::load_library_link;
use bookclerk_library::LibraryStore;
#[cfg(doc)]
use bookclerk_library::LINKED_FEED_EVERY;
use bookclerk_node_client::HostClientHandle;
use tokio::sync::watch;

use super::person_sync::library_link;
use crate::api::AppState;
use crate::node_api::host_linked_feed::{link_labels, queue_rank};
use crate::node_api::host_person::origin;

/// How often the loop looks whether the link is due, while connected.
const FEED_CHECK: Duration = Duration::from_secs(300);

/// Queues a person's Discover ranking.
pub trait FeedRanker: Send + Sync + 'static {
    /// Queues the ranking of `user_id`'s feed.
    fn rank(&self, user_id: i64) -> impl Future<Output = ()> + Send;
}

/// The daemon's [`FeedRanker`]: a `discover_feed` job.
pub struct DaemonRanker {
    /// The daemon whose job queue takes the ranking.
    pub state: Arc<AppState>,
}

impl FeedRanker for DaemonRanker {
    async fn rank(&self, user_id: i64) {
        queue_rank(&self.state, user_id).await;
    }
}

/// Trades one link's person's feed with the library.
pub struct LinkedFeedSync<R> {
    /// This install's library.
    pub library: LibraryStore,
    /// The library this link joined.
    pub library_id: String,
    /// The link's client.
    pub handle: HostClientHandle,
    /// Queues the person's ranking.
    pub ranker: R,
}

impl<R: FeedRanker> LinkedFeedSync<R> {
    /// Runs exchanges until `shutdown` turns true.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let mut connections = self.handle.connections();
        loop {
            if *shutdown.borrow() {
                return;
            }
            if self.handle.is_connected() {
                match self.exchange_once().await {
                    Ok(Some(cards)) => tracing::debug!(
                        library_id = %self.library_id,
                        cards,
                        "traded Discover picks with the library"
                    ),
                    Ok(None) => {}
                    Err(err) => tracing::warn!(
                        library_id = %self.library_id,
                        error = %err,
                        "could not trade Discover picks with the library; retrying later"
                    ),
                }
            }
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                changed = connections.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                () = tokio::time::sleep(FEED_CHECK) => {}
            }
        }
    }

    /// One exchange, when the link is bound and due.
    ///
    /// # Returns
    ///
    /// How many of the library's cards were stored, or `None` when the
    /// link was not due.
    ///
    /// # Errors
    ///
    /// Returns an error when the library cannot be reached or refuses, or
    /// a local read or write fails.
    pub async fn exchange_once(&self) -> anyhow::Result<Option<usize>> {
        let link_id = library_link(&self.library_id);
        let now = chrono::Utc::now();
        let person = load_library_link(&self.library, &self.library_id)
            .await?
            .filter(|link| link.is_active() && link.remote_node_id == self.handle.node_id())
            .and_then(|link| link.person_user_id);
        let Some(person) = person else {
            return Ok(None);
        };
        // The person sync binds the link; until it has, nothing is due.
        if !self.library.linked_feed_due(&link_id, now).await? {
            return Ok(None);
        }
        let own = origin(&self.library).await?;
        let labels = link_labels(&self.library, person).await?;
        let mine = bookclerk_discover::linked_feed_for(
            &self.library,
            person,
            &own,
            Some(&self.library_id),
            &labels,
        )
        .await
        .context("reading the person's feed")?;
        if mine.refreshing {
            self.ranker.rank(person).await;
        }
        let (cards, _refreshing) = self
            .handle
            .discover_feed(mine.cards)
            .await
            .map_err(|err| anyhow::anyhow!("discover.feed: {err:?}"))?;
        // A leave that finished while the frame was out must not store
        // the library's cards for the person.
        let still = load_library_link(&self.library, &self.library_id)
            .await?
            .is_some_and(|link| {
                link.is_active()
                    && link.person_user_id == Some(person)
                    && link.remote_node_id == self.handle.node_id()
            });
        if !still {
            return Ok(None);
        }
        let sender = labels
            .get(&link_id)
            .cloned()
            .unwrap_or_else(|| "your library".to_string());
        let stored = self
            .library
            .store_linked_cards(&link_id, person, &own, &sender, &cards, now)
            .await
            .context("storing the library's picks")?;
        self.library.mark_linked_feed(&link_id, now).await?;
        self.ranker.rank(person).await;
        Ok(Some(stored))
    }
}

#[cfg(test)]
#[path = "linked_feed_tests.rs"]
mod tests;
