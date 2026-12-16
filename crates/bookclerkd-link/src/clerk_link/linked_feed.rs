//! On a clerk: trading Discover feeds for the card's person with the
//! library (`docs/adr/person-state.md`, *Linked recommendations*).
//!
//! While the clerk socket is welcomed, the reader looks every
//! [`FEED_CHECK`] whether the card's person link (`card:<library id>`) is
//! due ([`LINKED_FEED_EVERY`]). When it is, it sends the person's stored
//! feed here (`discover.feed`, [`bookclerk_discover::linked_feed_for`]),
//! stores the library's answer (`discover.cards`) as the person's
//! candidates ([`LibraryStore::store_linked_cards`]) and queues the
//! person's ranking, as a branch does over the node socket
//! ([`crate::library_link::linked_feed`]). A patron link trades the
//! patron's feed the same way, over its own person link.

use std::time::Duration;

use anyhow::Context as _;
use bookclerk_library::LibraryStore;
#[cfg(doc)]
use bookclerk_library::LINKED_FEED_EVERY;
use bookclerk_node_proto::{ClerkFrame, LinkedCard};

use super::CardHolder;
use crate::node_api::host_linked_feed::link_labels;
use crate::node_api::host_person::origin;

/// How often a connected reader looks whether the card's link is due.
pub const FEED_CHECK: Duration = Duration::from_secs(300);

/// A `discover.feed` sent, waiting for the library's cards.
pub(super) struct FeedAsk {
    /// The sign-in the frame was sent for.
    signed_in_at: String,
    /// The card's local person.
    pub(super) person: i64,
    /// This install's library id: the cards' origin and the clerk id.
    own: String,
    /// What this install calls the library, for the cards' reasons.
    sender: String,
    /// When the frame was sent: what the link is marked with.
    sent_at: chrono::DateTime<chrono::Utc>,
}

impl FeedAsk {
    /// The sign-in the frame was made for: a socket opened for another
    /// one must not carry it.
    pub(super) fn signed_in_at(&self) -> &str {
        &self.signed_in_at
    }
}

/// The frame to send for `holder`'s card of `library_id`, when it is
/// bound to a local person and due.
///
/// # Returns
///
/// The frame, what its answer needs, and whether this install's own feed
/// was stale (so the caller queues its ranking); `None` when nothing is
/// due.
///
/// # Errors
///
/// Returns a local read error.
pub(super) async fn start(
    library: &LibraryStore,
    library_id: &str,
    holder: CardHolder,
) -> anyhow::Result<Option<(FeedAsk, ClerkFrame, bool)>> {
    let link = holder.person_link(library_id);
    let now = chrono::Utc::now();
    if holder.paused(library).await? {
        return Ok(None);
    }
    let Some(bound) = holder.binding(library, library_id).await? else {
        return Ok(None);
    };
    let person = bound.person;
    // The person pass binds the link; until it has, nothing is due.
    if !library.linked_feed_due(&link, now).await? {
        return Ok(None);
    }
    let own = origin(library).await?;
    let labels = link_labels(library, person).await?;
    let mine =
        bookclerk_discover::linked_feed_for(library, person, &own, Some(library_id), &labels)
            .await
            .context("reading the person's feed")?;
    let sender = labels
        .get(&link)
        .cloned()
        .unwrap_or_else(|| "your library".to_string());
    let frame = ClerkFrame::DiscoverFeed {
        clerk: own.clone(),
        cards: mine.cards,
    };
    Ok(Some((
        FeedAsk {
            signed_in_at: bound.signed_in_at,
            person,
            own,
            sender,
            sent_at: now,
        },
        frame,
        mine.refreshing,
    )))
}

/// Stores the library's answer to `ask`, unless the card was signed out,
/// or in again, while the frame was out.
///
/// # Returns
///
/// How many cards were stored, or `None` when the card changed.
///
/// # Errors
///
/// Returns a local read or write error.
pub(super) async fn finish(
    library: &LibraryStore,
    library_id: &str,
    holder: CardHolder,
    ask: &FeedAsk,
    cards: &[LinkedCard],
) -> anyhow::Result<Option<usize>> {
    // From the generation check through both writes, so an unlink or
    // relink can't clean up between them and have the cards come back;
    // the held step runs to its end even if this reader is aborted.
    let library = library.clone();
    let library_id = library_id.to_string();
    let signed_in_at = ask.signed_in_at.clone();
    let person = ask.person;
    let own = ask.own.clone();
    let sender = ask.sender.clone();
    let sent_at = ask.sent_at;
    let cards = cards.to_vec();
    holder
        .run_held(async move {
            if holder.paused(&library).await? {
                return Ok(None);
            }
            let still = holder
                .binding(&library, &library_id)
                .await?
                .is_some_and(|bound| bound.signed_in_at == signed_in_at && bound.person == person);
            if !still {
                return Ok(None);
            }
            let link = holder.person_link(&library_id);
            let stored = library
                .store_linked_cards(&link, person, &own, &sender, &cards, sent_at)
                .await
                .context("storing the library's picks")?;
            library.mark_linked_feed(&link, sent_at).await?;
            Ok(Some(stored))
        })
        .await
}
