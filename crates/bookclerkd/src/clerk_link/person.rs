//! On a clerk: keeping the card's person's own state in step with the
//! library (`docs/adr/person-state.md`).
//!
//! A card bound to a local user ([`ClerkLink::person_user_id`], the Owner
//! who signed in) exchanges that user's person records with the library
//! over the clerk socket, on the person link `card:<library id>`
//! ([`clerk_card_person_link`]). A pass runs on each connection, on every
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

use std::time::Duration;

use anyhow::Context as _;
use bookclerk_library::control_plane::{clerk_card_person_link, load_clerk_link, ClerkLink};
use bookclerk_library::LibraryStore;
use bookclerk_node_proto::{ClerkFrame, PersonRecord, MAX_CLERK_PERSON_BYTES};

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
pub(super) enum PersonAsk {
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
pub(super) enum Step {
    /// Send this frame and wait for its answer.
    Send(ClerkFrame, PersonAsk),
    /// The pass is over.
    Done,
}

/// One pass in flight.
pub(super) struct PersonPass {
    /// The card's library.
    library_id: String,
    /// The sign-in the pass runs for.
    signed_in_at: String,
    /// The local user.
    person: i64,
    /// The person link (`card:<library id>`).
    link: String,
    /// This install's library id: the versions' origin and the clerk id.
    origin: String,
    /// Pages pushed so far.
    pushes: usize,
    /// Pages pulled so far.
    pulls: usize,
}

impl PersonPass {
    /// Starts a pass for the card of `library_id`, or answers `None` when
    /// the card is bound to no local user (a binding an earlier pass left
    /// is forgotten then).
    ///
    /// # Errors
    ///
    /// Returns a local read or write error.
    pub(super) async fn start(
        library: &LibraryStore,
        library_id: &str,
    ) -> anyhow::Result<Option<(Self, Step)>> {
        let link = clerk_card_person_link(library_id);
        let card = load_clerk_link(library, library_id).await?;
        let Some((card, person)) = card
            .filter(ClerkLink::is_active)
            .and_then(|card| card.person_user_id.map(|person| (card, person)))
        else {
            library
                .forget_person_link(&link)
                .await
                .context("forgetting a card's person link")?;
            return Ok(None);
        };
        library
            .bind_person_link(&link, person)
            .await
            .context("binding the card's person")?;
        let mut pass = Self {
            library_id: library_id.to_string(),
            signed_in_at: card.created_at,
            person,
            link,
            origin: origin(library).await?,
            pushes: 0,
            pulls: 0,
        };
        let step = pass.push_from(library, 0).await?;
        Ok(Some((pass, step)))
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
        if !more || self.pushes >= MAX_PAGES_PER_PASS {
            library.person_outbox_page(&self.link, next).await?;
            return self.pull(library).await;
        }
        self.push_from(library, next).await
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
        if !self.still_bound(library).await? {
            return Ok(Step::Done);
        }
        if !records.is_empty() {
            // Writes made since the push become records first, so a
            // pulled record replaces one only when it is newer.
            library
                .materialize_person_changes(&self.origin, now_ms())
                .await
                .context("reading the person's changes")?;
            library
                .receive_person_records(&self.link, self.person, records)
                .await
                .context("storing the library's person records")?;
        }
        if cursor != after {
            library.set_person_pulled(&self.link, cursor).await?;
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
        // A sign-out that finished during the pass forgot the link before
        // this pass bound it again or stored what it pulled.
        self.still_bound(library).await?;
        Ok(Step::Done)
    }

    /// True while the card is still the sign-in and person the pass runs
    /// for; otherwise forgets the person link (again) and answers false.
    async fn still_bound(&self, library: &LibraryStore) -> anyhow::Result<bool> {
        let bound = load_clerk_link(library, &self.library_id)
            .await?
            .is_some_and(|card| {
                card.is_active()
                    && card.created_at == self.signed_in_at
                    && card.person_user_id == Some(self.person)
            });
        if !bound {
            library
                .forget_person_link(&self.link)
                .await
                .context("forgetting a card that ended during the pass")?;
        }
        Ok(bound)
    }
}
