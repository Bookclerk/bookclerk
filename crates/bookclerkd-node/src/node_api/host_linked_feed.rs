//! Recommendations between linked installs, on the library
//! (`docs/adr/person-state.md`, *Linked recommendations*).
//!
//! | Frame | Answer |
//! |---|---|
//! | `discover.feed {cards}` (node socket) | `discover.cards {cards, refreshing}`, `error {code: "invalid"}` or `error {code: "refused"}` |
//! | `discover.feed {clerk, cards}` (clerk socket) | `discover.cards {cards, refreshing}` or `error` |
//!
//! The side that dials (a branch, or a library card's clerk) sends its own
//! stored feed for the person the link is bound to, and gets the person's
//! feed here in return. The cards it sent are stored as the person's
//! candidates at most once every
//! [`LINKED_FEED_EVERY`](bookclerk_library::LINKED_FEED_EVERY) per link,
//! and the person's ranking is queued; the answer is the stored feed as it
//! stands, never one built while the other side waits. A feed that is
//! missing or older than its inputs is answered as it is, marked
//! `refreshing`, and its ranking is queued.

use std::collections::HashMap;
use std::time::Duration;

use bookclerk_library::control_plane::{
    list_clerk_links, list_library_links, trusted_branch_owner,
};
use bookclerk_library::{DiscoverSubject, JobTrigger, LibraryStore};
use bookclerk_node_proto::{
    linked_cards_problem, Body, ClerkSocketError, Frame, LibraryFrame, LinkedCard,
};

use super::host_person::{clerk_link, node_link, origin};
use super::work::{error, HostContext};
use crate::api::AppState;

/// How long a ranking queued by a feed exchange waits, so cards from
/// several links arriving together rank once.
const RANK_DELAY: Duration = Duration::from_secs(30);

/// What this install calls a `library:` or `card:` link's other side: the
/// host of the library's address, or the library's own name.
fn host_of(origin: &str) -> Option<String> {
    url::Url::parse(origin)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .filter(|host| !host.is_empty())
}

/// What this install calls the other side of each of `user_id`'s person
/// links, by link id, for the cards it passes on and the reasons on the
/// cards it receives.
///
/// # Errors
///
/// Returns the library read error.
#[doc(hidden)]
pub async fn link_labels(
    library: &LibraryStore,
    user_id: i64,
) -> bookclerk_library::Result<HashMap<String, String>> {
    let ids = library.person_link_ids(user_id).await?;
    let mut labels = HashMap::new();
    let mut libraries = None;
    let mut cards = None;
    for id in ids {
        let label = if let Some(library_id) = id.strip_prefix("library:") {
            if libraries.is_none() {
                libraries = Some(list_library_links(library).await?);
            }
            libraries
                .as_ref()
                .and_then(|links| links.iter().find(|l| l.parent_library_id == library_id))
                .and_then(|link| host_of(&link.owner_origin))
                .unwrap_or_else(|| "your library".to_string())
        } else if let Some(library_id) = id.strip_prefix("card:") {
            if cards.is_none() {
                cards = Some(list_clerk_links(library).await?);
            }
            cards
                .as_ref()
                .and_then(|links| links.iter().find(|l| l.library_id == library_id))
                .and_then(|link| {
                    Some(link.library_name.trim().to_string())
                        .filter(|name| !name.is_empty())
                        .or_else(|| host_of(&link.origin))
                })
                .unwrap_or_else(|| "your library".to_string())
        } else if id.starts_with("node:") {
            "your branch".to_string()
        } else if id.starts_with("clerk:") {
            "your app".to_string()
        } else {
            continue;
        };
        labels.insert(id, label);
    }
    Ok(labels)
}

/// Queues the ranking of `user_id`'s feed; a failure is logged, since the
/// next page read or event queues it again.
#[doc(hidden)]
pub async fn queue_rank(state: &AppState, user_id: i64) {
    let subject = DiscoverSubject::User(user_id);
    if let Err(err) = crate::discover_jobs::enqueue_discover_feed(
        state,
        &subject,
        JobTrigger::Scheduler,
        RANK_DELAY,
    )
    .await
    {
        tracing::debug!(error = %err, "could not queue a ranking after a feed exchange");
    }
}

/// One feed exchange on this side of `link`, bound to `user_id`: stores
/// `pushed` (when the link is due), and answers the person's feed here.
///
/// # Arguments
///
/// * `state` - The daemon, to queue rankings.
/// * `library` - This library.
/// * `link` - The person link.
/// * `user_id` - The person bound to it.
/// * `pushed` - The other side's cards, already checked.
///
/// # Errors
///
/// Returns the library error.
pub(crate) async fn exchange(
    state: &AppState,
    library: &LibraryStore,
    link: &str,
    user_id: i64,
    pushed: &[LinkedCard],
) -> bookclerk_library::Result<bookclerk_discover::LinkedFeed> {
    let now = chrono::Utc::now();
    let own = origin(library).await?;
    let labels = link_labels(library, user_id).await?;
    if library.linked_feed_due(link, now).await? {
        let sender = labels
            .get(link)
            .cloned()
            .unwrap_or_else(|| "a linked library".to_string());
        library
            .store_linked_cards(link, user_id, &own, &sender, pushed, now)
            .await?;
        library.mark_linked_feed(link, now).await?;
        queue_rank(state, user_id).await;
    }
    // The other side's own cards name it as their origin.
    let receiver = pushed
        .iter()
        .find(|card| card.hops == 1)
        .map(|card| card.origin.as_str());
    let feed = bookclerk_discover::linked_feed_for(library, user_id, &own, receiver, &labels)
        .await
        .map_err(|err| bookclerk_library::LibraryError::Invalid(err.to_string()))?;
    if feed.refreshing {
        queue_rank(state, user_id).await;
    }
    Ok(feed)
}

/// `discover.feed` from a branch.
pub(super) async fn feed(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    cards: &[LinkedCard],
) -> bookclerk_library::Result<Frame> {
    let Some(owner) = trusted_branch_owner(library, &host.node_id).await? else {
        return Ok(error(id, "refused", "not_a_branch"));
    };
    if let Some(problem) = linked_cards_problem(cards) {
        return Ok(error(id, "invalid", problem));
    }
    let link = node_link(&host.node_id);
    library.bind_person_link(&link, owner).await?;
    let feed = exchange(&host.state, library, &link, owner, cards).await?;
    // A leave or revocation that finished meanwhile forgot the link;
    // forget what this frame stored again.
    if trusted_branch_owner(library, &host.node_id).await? != Some(owner) {
        library.forget_person_link(&link).await?;
        return Ok(error(id, "refused", "not_a_branch"));
    }
    Ok(Frame::new(
        id,
        Body::DiscoverCards {
            cards: feed.cards,
            refreshing: feed.refreshing,
        },
    ))
}

/// `discover.feed` on the clerk socket: a library card's clerk sends its
/// own feed for the card's person and gets the person's feed here.
///
/// # Arguments
///
/// * `state` - The daemon, to queue rankings.
/// * `library` - The library snapshot the card was checked in.
/// * `person` - The card's person.
/// * `clerk` - The clerk install, already a well-formed id.
/// * `cards` - The clerk's cards.
pub(super) async fn clerk_feed(
    state: &AppState,
    library: &LibraryStore,
    person: i64,
    clerk: &str,
    cards: &[LinkedCard],
) -> LibraryFrame {
    if linked_cards_problem(cards).is_some() {
        return LibraryFrame::Error {
            code: ClerkSocketError::Refused,
        };
    }
    let link = clerk_link(person, clerk);
    let work = async {
        library.bind_person_link(&link, person).await?;
        library.touch_person_link(&link, chrono::Utc::now()).await?;
        exchange(state, library, &link, person, cards).await
    }
    .await;
    match work {
        Ok(feed) => LibraryFrame::DiscoverCards {
            cards: feed.cards,
            refreshing: feed.refreshing,
        },
        Err(err) => {
            tracing::warn!(error = %err, "could not exchange feeds with a clerk");
            LibraryFrame::Error {
                code: ClerkSocketError::Unavailable,
            }
        }
    }
}
