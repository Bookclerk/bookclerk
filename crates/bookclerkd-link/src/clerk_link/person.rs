//! On a clerk: keeping the card's person's own state in step with the
//! library (`docs/adr/person-state.md`).
//!
//! A card bound to a local user ([`bookclerk_library::control_plane::ClerkLink::person_user_id`], the Owner
//! who signed in) exchanges that user's person records with the library
//! over the clerk socket, on the person link `card:<library id>`
//! ([`bookclerk_library::control_plane::clerk_card_person_link`]). A pass runs on each connection, on every
//! `changed` frame naming the `person` topic, on each local commit to the
//! person tables, and every [`PERSON_POLL`], at most once every
//! [`PERSON_GAP`]. It:
//!
//! 1. turns this install's change markers into records and pushes the
//!    records waiting for the card (`person.push`), a page at a time
//!    (at most [`MAX_CLERK_PERSON_BYTES`] each), confirming each page once
//!    the library stored it;
//! 2. pulls the records the library has for this clerk (`person.pull`),
//!    stores the newer ones and writes them into the person's tables, and
//!    confirms the page with the next pull.
//!
//! The clerk names itself by this install's library id, so each clerk of
//! one person has its own queue on the library. Signing the card out, or
//! in as another person, forgets the person link here (and takes back
//! what it wrote), as leaving a library does on a branch.
//!
//! A patron link ([`CardHolder::Patron`]) runs the same pass for that
//! patron over the person link `patron:<library id>:<user id>`.

use std::time::Duration;

use anyhow::Context as _;
use bookclerk_library::LibraryStore;
use bookclerk_node_proto::{ClerkFrame, PersonRecord, MAX_CLERK_PERSON_BYTES};

use super::CardHolder;
use crate::node_api::host_person::{now_ms, origin};

/// Between passes while connected, besides the library's `changed`
/// frames and local commits.
pub const PERSON_POLL: Duration = Duration::from_secs(300);

/// Shortest time between the starts of two passes, so a busy library's
/// `changed` frames fold into one pass.
pub const PERSON_GAP: Duration = Duration::from_secs(2);

/// Most pages pushed, and most pulled, in one pass, so a pass always ends.
const MAX_PAGES_PER_PASS: usize = 20;

/// What a person frame sent waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum PersonAsk {
    /// A `person.push`: once stored, the outbox is confirmed up to `next`.
    Push {
        /// The page's cursor.
        next: u64,
        /// Whether more records waited after the page.
        more: bool,
    },
    /// A `person.pull` that confirmed `after`.
    Pull {
        /// The cursor the pull carried.
        after: u64,
    },
}

/// What a pass does next.
#[doc(hidden)]
pub enum Step {
    /// Send this frame and wait for its answer.
    Send(ClerkFrame, PersonAsk),
    /// The pass is over.
    Done,
}

/// One pass in flight.
#[doc(hidden)]
pub struct PersonPass {
    /// The card's library.
    library_id: String,
    /// Whose card: this install's or a patron's.
    holder: CardHolder,
    /// The sign-in the pass runs for.
    signed_in_at: String,
    /// The local user.
    person: i64,
    /// The person link (`card:<library id>` or
    /// `patron:<library id>:<user id>`).
    link: String,
    /// This install's library id: the versions' origin and the clerk id.
    origin: String,
    /// Pages pushed so far.
    pushes: usize,
    /// Pages pulled so far.
    pulls: usize,
}

impl PersonPass {
    /// Starts a pass for `holder`'s card of `library_id`, or answers
    /// `None` when the card is bound to no local user (a binding an earlier
    /// pass left is forgotten then) or is paused ([`CardHolder::paused`],
    /// which keeps it).
    ///
    /// # Errors
    ///
    /// Returns a local read or write error.
    pub(super) async fn start(
        library: &LibraryStore,
        library_id: &str,
        holder: CardHolder,
    ) -> anyhow::Result<Option<(Self, Step)>> {
        let link = holder.person_link(library_id);
        // The binding read and the write after it see no relink or unlink
        // in between, and run to their end even if this reader is aborted.
        let bound = {
            let library = library.clone();
            let library_id = library_id.to_string();
            let link = link.clone();
            holder
                .run_held(async move {
                    // A paused card exchanges nothing and keeps what crossed.
                    if holder.paused(&library).await? {
                        return Ok(None);
                    }
                    let Some(bound) = holder.binding(&library, &library_id).await? else {
                        library
                            .forget_person_link(&link)
                            .await
                            .context("forgetting a card's person link")?;
                        return Ok(None);
                    };
                    library
                        .bind_person_link(&link, bound.person)
                        .await
                        .context("binding the card's person")?;
                    Ok(Some(bound))
                })
                .await?
        };
        let Some(bound) = bound else {
            return Ok(None);
        };
        let mut pass = Self {
            library_id: library_id.to_string(),
            holder,
            signed_in_at: bound.signed_in_at,
            person: bound.person,
            link,
            origin: origin(library).await?,
            pushes: 0,
            pulls: 0,
        };
        let step = pass.push_from(library, 0).await?;
        Ok(Some((pass, step)))
    }

    /// The sign-in the pass runs for: a socket opened for another one
    /// must not carry it.
    pub(super) fn signed_in_at(&self) -> &str {
        &self.signed_in_at
    }

    /// The next page to push after confirming the outbox up to `acked`,
    /// or the pull once nothing waits.
    async fn push_from(&mut self, library: &LibraryStore, mut acked: u64) -> anyhow::Result<Step> {
        while self.pushes < MAX_PAGES_PER_PASS {
            library
                .materialize_person_changes(&self.origin, now_ms())
                .await
                .context("reading the person's changes")?;
            let page = library
                .person_outbox_page_within(&self.link, acked, MAX_CLERK_PERSON_BYTES)
                .await?;
            if page.records.is_empty() {
                if page.next > acked {
                    // Only rows whose records are gone: confirm them.
                    library.person_outbox_page(&self.link, page.next).await?;
                }
                if !page.more {
                    break;
                }
                acked = page.next;
                self.pushes += 1;
                continue;
            }
            return Ok(Step::Send(
                ClerkFrame::PersonPush {
                    clerk: self.origin.clone(),
                    records: page.records,
                },
                PersonAsk::Push {
                    next: page.next,
                    more: page.more,
                },
            ));
        }
        self.pull(library).await
    }

    /// The pull after the cursor this install last stored.
    async fn pull(&mut self, library: &LibraryStore) -> anyhow::Result<Step> {
        let after = library
            .person_link(&self.link)
            .await?
            .map_or(0, |link| link.pulled_after);
        Ok(Step::Send(
            ClerkFrame::PersonPull {
                clerk: self.origin.clone(),
                cursor: after,
            },
            PersonAsk::Pull { after },
        ))
    }

    /// The library stored a pushed page: confirm it and push the next.
    ///
    /// # Errors
    ///
    /// Returns a local read or write error.
    pub(super) async fn applied(
        &mut self,
        library: &LibraryStore,
        next: u64,
        more: bool,
    ) -> anyhow::Result<Step> {
        self.pushes += 1;
        let fence = self.fence(library);
        let pushes = self.pushes;
        // Paused or signed out since the page went: nothing more is sent.
        // A paused card keeps its link, so the page the library stored is
        // confirmed and not sent again; a signed-out one was forgotten.
        let go_on = self
            .holder
            .run_held(async move {
                if !fence.still_bound().await? {
                    if fence.holder.paused(&fence.library).await? {
                        fence.library.person_outbox_page(&fence.link, next).await?;
                    }
                    return Ok(None);
                }
                if !more || pushes >= MAX_PAGES_PER_PASS {
                    fence.library.person_outbox_page(&fence.link, next).await?;
                    return Ok(Some(false));
                }
                Ok(Some(true))
            })
            .await?;
        match go_on {
            None => Ok(Step::Done),
            Some(false) => self.pull(library).await,
            Some(true) => self.push_from(library, next).await,
        }
    }

    /// The library answered a pull: store the records and pull again while
    /// more wait.
    ///
    /// # Errors
    ///
    /// Returns an error for an answer that moves the cursor back, says
    /// more wait without moving it, or carries a record that breaks a
    /// rule; and a local read or write error.
    pub(super) async fn records(
        &mut self,
        library: &LibraryStore,
        after: u64,
        records: &[PersonRecord],
        cursor: u64,
        more: bool,
    ) -> anyhow::Result<Step> {
        if cursor < after || (cursor == after && more) {
            anyhow::bail!("the library moved the person cursor back");
        }
        if let Some(problem) = bookclerk_node_proto::person_records_problem(records, now_ms()) {
            anyhow::bail!("the library sent person records this clerk refuses: {problem}");
        }
        // The generation check and the writes after it are one step, run
        // to its end even if this reader is aborted: a relink in between
        // would leave this sign-in's records and cursor on the
        // replacement, which shares the person link id.
        let fence = self.fence(library);
        let origin = self.origin.clone();
        let records = records.to_vec();
        let stored = self
            .holder
            .run_held(async move {
                if !fence.still_bound().await? {
                    return Ok(false);
                }
                if !records.is_empty() {
                    // Writes made since the push become records first, so
                    // a pulled record replaces one only when it is newer.
                    fence
                        .library
                        .materialize_person_changes(&origin, now_ms())
                        .await
                        .context("reading the person's changes")?;
                    fence
                        .library
                        .receive_person_records(&fence.link, fence.person, &records)
                        .await
                        .context("storing the library's person records")?;
                }
                if cursor != after {
                    fence.library.set_person_pulled(&fence.link, cursor).await?;
                }
                Ok(true)
            })
            .await?;
        if !stored {
            return Ok(Step::Done);
        }
        self.pulls += 1;
        if more && self.pulls < MAX_PAGES_PER_PASS {
            return Ok(Step::Send(
                ClerkFrame::PersonPull {
                    clerk: self.origin.clone(),
                    cursor,
                },
                PersonAsk::Pull { after: cursor },
            ));
        }
        // Every pass, so a record that waited for its book is written once
        // the book is here.
        library
            .apply_pending_person_records(Some(self.person))
            .await
            .context("writing the library's person records")?;
        // A card that ended during the pass is forgotten (again).
        let fence = self.fence(library);
        self.holder
            .run_held(async move { fence.still_bound().await })
            .await?;
        Ok(Step::Done)
    }

    /// What [`Fence::still_bound`] checks for this pass.
    fn fence(&self, library: &LibraryStore) -> Fence {
        Fence {
            library: library.clone(),
            holder: self.holder,
            library_id: self.library_id.clone(),
            signed_in_at: self.signed_in_at.clone(),
            person: self.person,
            link: self.link.clone(),
        }
    }
}

/// A pass's sign-in, owned, so a held step can run in a task of its own
/// ([`CardHolder::run_held`]).
struct Fence {
    /// The library store.
    library: LibraryStore,
    /// Whose card.
    holder: CardHolder,
    /// The card's library.
    library_id: String,
    /// The sign-in the pass runs for.
    signed_in_at: String,
    /// The local user.
    person: i64,
    /// The person link.
    link: String,
}

impl Fence {
    /// True while the card is still the sign-in and person the pass runs
    /// for. A card that ended forgets the person link (again); one paused
    /// or signed in again meanwhile answers false and keeps it.
    async fn still_bound(&self) -> anyhow::Result<bool> {
        let library = &self.library;
        // Paused during the pass: stop, but keep what crossed.
        if self.holder.paused(library).await? {
            return Ok(false);
        }
        let binding = self.holder.binding(library, &self.library_id).await?;
        let bound = binding.as_ref().is_some_and(|bound| {
            bound.signed_in_at == self.signed_in_at && bound.person == self.person
        });
        // Only a card that ended forgets the link: a newer sign-in holds
        // the same link id now, and what it brought is its own.
        if binding.is_none() {
            library
                .forget_person_link(&self.link)
                .await
                .context("forgetting a card that ended during the pass")?;
        }
        Ok(bound)
    }
}
