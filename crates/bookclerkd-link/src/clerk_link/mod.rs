//! On a clerk: the libraries this install holds a library card for, and
//! the books it reads from them for its person.
//!
//! A clerk signs in to a library as a person ([`api`]: Settings → Other libraries → Library
//! cards) and is not a node of it: it claims no work, runs none
//! of that library's plugins, and holds a card instead of node keys
//! (`bookclerk_control_plane::record_clerk_link`).
//!
//! For every active clerk link, one [`ClerkReader`] keeps the library's
//! clerk socket (`GET /api/clerk/v1/connect`) open with the card:
//!
//! - on each connection, on every `changed` frame naming the `library`
//!   topic, and every [`READ_POLL`], it reads every page of the person's
//!   books (`books` → `books.page`) into the window books rows
//!   (`control_plane::window_books`), keyed by the library id,
//!   so "Your books in other libraries" merges them with those of window
//!   links. Once the last page is in, the books the read no longer named
//!   are dropped; a read cut short drops nothing.
//! - while the socket is welcomed, this install's acquires may ask the
//!   reader for the library's copy of a title ([`copies`]): it sends
//!   `copy.grant` and hands the acquire the `copy.granted` answer, or
//!   nothing when the library answers `error`. The library answers frames
//!   in the order they were asked, so each answer goes to the oldest
//!   frame still waiting for one.
//! - a library that ends the card (close [`CLOSE_UNAUTHORIZED`], or 401 on
//!   the upgrade) signs the link out here: its card and books are dropped
//!   and the link stays listed as signed out, to sign in again.
//! - a lost connection is dialed again with a growing delay
//!   ([`RECONNECT_MIN`] to [`RECONNECT_MAX`]).
//!
//! On a branch, a patron's own link to their account on a library the
//! branch joined ([`patrons`], `bookclerk_control_plane`'s patron
//! links) runs the same reader with [`CardHolder::Patron`]: it dials the
//! library's clerk socket with the patron's token at the branch link's
//! address and only keeps that patron's own state and Discover picks in
//! step. It reads no books and asks for no copies, and a link whose
//! branch link is gone is ended at the library and signed out here.
//!
//! [`spawn_clerk_links`] starts one reader per active link of the live
//! library (cards and patron links alike), starts readers for links
//! signed in later ([`notify_clerk_links_changed`]), stops those signed
//! out, and restarts the set on the new store after a database swap.

pub mod api;
#[doc(hidden)]
pub mod copies;
pub mod linked_feed;
pub mod patrons;
pub mod person;
pub mod requests;
pub mod stores;

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use bookclerk_control_plane::{
    clerk_card_person_link, discard_window_read, finish_signed_out_patron_links,
    finish_window_read, list_clerk_links, list_patron_links, load_clerk_card, load_clerk_link,
    load_library_link, load_patron_card, load_patron_link, patron_person_link, record_window_page,
    sign_out_clerk_link, sign_out_patron_link, window_read_stamp, LibraryCard, LiveTopic,
};
use bookclerk_library::LibraryStore;
use bookclerk_node_client::{DialError, OwnerEndpoint, OwnerSocket, SocketMessage as Message};
use bookclerk_node_proto::{
    parse_library_frame, ClerkFrame, ClerkSocketError, ClerkTopic, LibraryFrame, WindowCursor,
    MAX_FRAME_BYTES,
};
use futures::{SinkExt as _, StreamExt as _};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use self::copies::GrantAsk;
use self::person::{PersonAsk, PersonPass, Step, PERSON_GAP, PERSON_POLL};
use crate::api::AppState;
use crate::live::CLOSE_UNAUTHORIZED;
use bookclerk_library::commit_signal::{self, CommitTopic};

/// Between reads while connected, besides the library's `changed` frames.
pub const READ_POLL: Duration = Duration::from_secs(1800);

/// First delay before a lost clerk socket is dialed again.
pub const RECONNECT_MIN: Duration = Duration::from_secs(5);

/// Longest delay between attempts to dial a clerk socket.
pub const RECONNECT_MAX: Duration = Duration::from_secs(300);

/// How long the library may take to answer one `books` frame.
const PAGE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long after a library answers `error` to a `books` frame the read
/// is tried again.
const ERROR_RETRY: Duration = Duration::from_secs(60);

/// How often the supervisor reads the links again without being told.
const SUPERVISE_POLL: Duration = Duration::from_secs(60);

/// Most pages one read takes, so a read always ends (as the window
/// reader's limit: the library's cursor must move forward on every page).
const MAX_PAGES_PER_READ: usize = 1_000_000;

/// Bumped when a clerk link is signed in or out here; wakes the
/// supervisor.
static CLERK_LINKS_CHANGED: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);

/// Tells the supervisor the clerk links changed (a sign-in or a sign-out
/// here), so a reader starts or stops at once.
pub fn notify_clerk_links_changed() {
    CLERK_LINKS_CHANGED.send_modify(|generation| *generation = generation.wrapping_add(1));
}

/// Starts the clerk-link supervisor.
pub fn spawn_clerk_links(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("clerk_link", supervise_clerk_links(state));
}

/// Whose card a reader dials with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardHolder {
    /// This install's library card (a clerk link), bound to the Owner who
    /// signed in.
    Install,
    /// A patron's link to their own account on a library this branch
    /// joined; the local user id.
    Patron(i64),
}

/// The local person a card keeps in step, and the sign-in it was bound
/// at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Binding {
    /// RFC 3339 time of the sign-in: a later sign-in replaces the card.
    pub(crate) signed_in_at: String,
    /// The local user.
    pub(crate) person: i64,
}

impl CardHolder {
    /// The person link the card's state goes over here.
    #[must_use]
    pub fn person_link(self, library_id: &str) -> String {
        match self {
            Self::Install => clerk_card_person_link(library_id),
            Self::Patron(user_id) => patron_person_link(library_id, user_id),
        }
    }

    /// The person the card of `library_id` keeps in step right now, or
    /// `None` when it is signed out or bound to nobody.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub(crate) async fn binding(
        self,
        library: &LibraryStore,
        library_id: &str,
    ) -> bookclerk_library::Result<Option<Binding>> {
        Ok(match self {
            Self::Install => load_clerk_link(library, library_id)
                .await?
                .filter(|link| link.is_active())
                .and_then(|link| {
                    link.person_user_id.map(|person| Binding {
                        signed_in_at: link.created_at,
                        person,
                    })
                }),
            Self::Patron(user_id) => {
                let Some(link) = load_patron_link(library, library_id, user_id)
                    .await?
                    .filter(|link| link.is_active())
                else {
                    return Ok(None);
                };
                // Once the branch's own link binds the patron, it carries
                // their state; this link stops (and is retired on the next
                // dial).
                if load_library_link(library, library_id)
                    .await?
                    .is_some_and(|branch| branch.person_user_id == Some(user_id))
                {
                    return Ok(None);
                }
                Some(Binding {
                    signed_in_at: link.created_at,
                    person: user_id,
                })
            }
        })
    }

    /// True while the card's exchange waits without ending: a patron who
    /// is not active here (disabled, or not yet set up) exchanges nothing,
    /// but keeps what crossed until they are active again or unlink. A
    /// deleted patron's link is gone with them, so it is not paused but
    /// unbound.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub(crate) async fn paused(self, library: &LibraryStore) -> bookclerk_library::Result<bool> {
        Ok(match self {
            Self::Install => false,
            Self::Patron(user_id) => library
                .get_user(user_id)
                .await?
                .is_some_and(|user| user.status != bookclerk_library::UserStatus::Active),
        })
    }

    /// Runs `work`, for a patron's card while holding patron links still
    /// ([`hold_patron_links`](bookclerk_control_plane::hold_patron_links)),
    /// so a generation check and the local writes after it see no relink
    /// or unlink in between. The held work runs in a task of its own that
    /// owns the hold: if the reader is aborted meanwhile, the work still
    /// runs to its end before a relink or unlink can start, since a
    /// database call already sent finishes anyway. This install's card
    /// needs no hold.
    ///
    /// # Errors
    ///
    /// Returns `work`'s error, or the held task's panic.
    pub async fn run_held<T, F>(self, work: F) -> anyhow::Result<T>
    where
        F: std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        T: Send + 'static,
    {
        match self {
            Self::Install => work.await,
            Self::Patron(_) => bookclerk_config::task::spawn(async move {
                let _hold = bookclerk_control_plane::hold_patron_links().await;
                work.await
            })
            .await
            .map_err(|err| anyhow::anyhow!("a held patron link step failed: {err}"))?,
        }
    }

    /// The key a supervisor keeps the reader under.
    fn reader_key(self, library_id: &str) -> String {
        match self {
            Self::Install => library_id.to_string(),
            Self::Patron(user_id) => patron_person_link(library_id, user_id),
        }
    }
}

/// One running reader.
struct Running {
    /// Tells the reader to stop.
    stop: watch::Sender<bool>,
    /// The reader's task.
    task: JoinHandle<()>,
}

/// Stops `run` and waits a moment for it, aborting it if it does not exit.
async fn stop_reader(run: Running) {
    let _ = run.stop.send(true);
    let mut task = run.task;
    if tokio::time::timeout(Duration::from_secs(5), &mut task)
        .await
        .is_err()
    {
        task.abort();
    }
}

/// Runs one reader per active clerk link of the live library until the
/// library is swapped, then stops them and starts the new store's set.
async fn supervise_clerk_links(state: Arc<AppState>) {
    let mut swaps = state.library_swaps.subscribe();
    let mut changes = CLERK_LINKS_CHANGED.subscribe();
    loop {
        swaps.borrow_and_update();
        let library = state.library_snapshot().await;
        let mut running: BTreeMap<String, Running> = BTreeMap::new();
        let swapped = loop {
            changes.borrow_and_update();
            match active_cards(&library).await {
                Ok(active) => {
                    let gone: Vec<String> = running
                        .keys()
                        .filter(|key| !active.contains_key(*key))
                        .cloned()
                        .collect();
                    for key in gone {
                        if let Some(run) = running.remove(&key) {
                            stop_reader(run).await;
                        }
                    }
                    for (key, (library_id, holder)) in active {
                        let finished = running.get(&key).is_some_and(|run| run.task.is_finished());
                        if running.contains_key(&key) && !finished {
                            continue;
                        }
                        let (stop, shutdown) = watch::channel(false);
                        let reader = ClerkReader {
                            library: library.clone(),
                            library_id,
                            holder,
                            daemon: Some(Arc::clone(&state)),
                        };
                        let task = bookclerk_config::task::spawn(reader.run(shutdown));
                        running.insert(key, Running { stop, task });
                    }
                }
                Err(err) => {
                    tracing::warn!(error = %err, "could not read this install's library cards; retrying");
                }
            }
            // A patron link's sign-out whose clean-up stopped half way is
            // finished here.
            if let Err(err) = finish_signed_out_patron_links(&library).await {
                tracing::warn!(error = %err, "could not finish cleaning up signed-out patron links; retrying");
            }
            tokio::select! {
                changed = swaps.changed() => break changed.is_ok(),
                Ok(()) = changes.changed() => {}
                () = tokio::time::sleep(SUPERVISE_POLL) => {}
            }
        };
        for run in std::mem::take(&mut running).into_values() {
            stop_reader(run).await;
        }
        if !swapped {
            return;
        }
    }
}

/// Every active card and patron link, by the key its reader runs under.
///
/// # Errors
///
/// Returns the read error.
async fn active_cards(
    library: &LibraryStore,
) -> bookclerk_library::Result<BTreeMap<String, (String, CardHolder)>> {
    let mut active = BTreeMap::new();
    for link in list_clerk_links(library).await? {
        if link.is_active() {
            let holder = CardHolder::Install;
            active.insert(
                holder.reader_key(&link.library_id),
                (link.library_id, holder),
            );
        }
    }
    for link in list_patron_links(library).await? {
        if link.is_active() {
            let holder = CardHolder::Patron(link.user_id);
            active.insert(
                holder.reader_key(&link.library_id),
                (link.library_id, holder),
            );
        }
    }
    Ok(active)
}

/// How one connection to the library ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEnd {
    /// The reader was told to stop.
    Shutdown,
    /// The link is gone or signed out here; nothing more to dial.
    Inactive,
    /// The library ended the card; the link is now signed out.
    SignedOut,
    /// The connection was lost after it was welcomed; dial again soon.
    Lost,
}

/// Reads one library's books for this install's person over its clerk
/// socket.
pub struct ClerkReader {
    /// This install's library.
    pub library: LibraryStore,
    /// The library the card is for.
    pub library_id: String,
    /// Whose card: this install's, or a patron's (which reads no books and
    /// asks for no copies).
    pub holder: CardHolder,
    /// The daemon, to queue the person's ranking after a feed exchange;
    /// `None` queues none.
    pub daemon: Option<Arc<AppState>>,
}

/// What [`ClerkReader::start_feed`] did.
enum FeedStart {
    /// Nothing was due, or the feed could not be read.
    Nothing,
    /// The feed was sent; its answer is due by the instant.
    Sent(linked_feed::FeedAsk, tokio::time::Instant),
    /// The card was signed in again since the socket opened: nothing was
    /// sent.
    Relinked,
}

/// A frame sent to the library that waits for its answer.
enum Asked {
    /// A `books` frame of the read in progress.
    Books,
    /// A `copy.grant` an acquire waits on.
    Grant(GrantAsk),
    /// A `person.push` or `person.pull` of the person pass in progress.
    Person(PersonAsk),
    /// The `discover.feed` in flight.
    Feed,
}

/// One read in progress over the socket.
struct Read {
    /// The read's stamp ([`window_read_stamp`]).
    seen_at: String,
    /// The cursor the outstanding `books` frame asked with.
    after: WindowCursor,
    /// Pages taken so far.
    pages: usize,
    /// Editions stored so far.
    stored: usize,
    /// When the outstanding page must have arrived.
    deadline: tokio::time::Instant,
}

impl ClerkReader {
    /// Dials the library until the link is signed out, gone, or `shutdown`
    /// turns true.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let mut delay = RECONNECT_MIN;
        loop {
            if *shutdown.borrow() {
                return;
            }
            match self.session(&mut shutdown).await {
                Ok(SessionEnd::Shutdown | SessionEnd::Inactive) => return,
                Ok(SessionEnd::SignedOut) => {
                    tracing::info!(
                        library_id = %self.library_id,
                        "the library ended this install's library card; signed out"
                    );
                    return;
                }
                Ok(SessionEnd::Lost) => delay = RECONNECT_MIN,
                Err(err) => tracing::warn!(
                    library_id = %self.library_id,
                    error = %err,
                    "could not read the library's books with the library card; retrying later"
                ),
            }
            tokio::select! {
                result = shutdown.changed() => {
                    if result.is_err() {
                        return;
                    }
                }
                () = tokio::time::sleep(delay) => {}
            }
            delay = (delay * 2).min(RECONNECT_MAX);
        }
    }

    /// Signs the link out here and tells the web app. `signed_in_at` is
    /// the sign-in the socket was dialed with: a patron link made since is
    /// left alone.
    async fn sign_out(&self, signed_in_at: &str) -> anyhow::Result<SessionEnd> {
        match self.holder {
            CardHolder::Install => {
                sign_out_clerk_link(&self.library, &self.library_id).await?;
            }
            CardHolder::Patron(user_id) => {
                sign_out_patron_link(&self.library, &self.library_id, user_id, signed_in_at)
                    .await?;
            }
        }
        crate::live::poke(LiveTopic::Libraries);
        Ok(SessionEnd::SignedOut)
    }

    /// Where to dial and with which card: the clerk link's address, or
    /// for a patron link the address of this branch's link to the same
    /// library. A patron link whose branch link is gone is ended at the
    /// library and signed out here.
    ///
    /// # Returns
    ///
    /// The endpoint, the card, and the sign-in it belongs to; `None` when
    /// there is nothing to dial.
    ///
    /// # Errors
    ///
    /// Returns a local read or write error, or an address that does not
    /// parse.
    async fn dial_target(&self) -> anyhow::Result<Option<(OwnerEndpoint, LibraryCard, String)>> {
        match self.holder {
            CardHolder::Install => {
                let Some(link) = load_clerk_link(&self.library, &self.library_id).await? else {
                    return Ok(None);
                };
                if !link.is_active() {
                    return Ok(None);
                }
                let card = load_clerk_card(&self.library, &link).await?;
                let endpoint = OwnerEndpoint::new(&link.origin, link.spki_pin.as_deref())?;
                Ok(Some((endpoint, card, link.created_at)))
            }
            CardHolder::Patron(user_id) => {
                let Some(link) = load_patron_link(&self.library, &self.library_id, user_id).await?
                else {
                    return Ok(None);
                };
                if !link.is_active() {
                    return Ok(None);
                }
                let Some(branch) = load_library_link(&self.library, &self.library_id)
                    .await?
                    .filter(|branch| branch.is_active())
                else {
                    // The branch left: the patron's link goes with it.
                    if let Some(pending) = patrons::retire_patron_link(&self.library, &link).await?
                    {
                        pending.spawn();
                    }
                    return Ok(None);
                };
                if branch.person_user_id == Some(user_id) {
                    // The branch's own link binds the patron now and keeps
                    // their state in step; two links would carry it twice.
                    if let Some(pending) = patrons::retire_patron_link(&self.library, &link).await?
                    {
                        pending.spawn();
                    }
                    return Ok(None);
                }
                let card = load_patron_card(&self.library, &link).await?;
                let endpoint =
                    OwnerEndpoint::new(&branch.owner_origin, branch.spki_pin.as_deref())?;
                Ok(Some((endpoint, card, link.created_at)))
            }
        }
    }

    /// Dials the clerk socket once and serves it until it ends.
    ///
    /// # Errors
    ///
    /// Returns an error when the card cannot be read, the library cannot
    /// be reached or refuses (other than ending the card), it sends a frame
    /// the clerk cannot read, or a local write fails.
    pub async fn session(
        &self,
        shutdown: &mut watch::Receiver<bool>,
    ) -> anyhow::Result<SessionEnd> {
        let Some((endpoint, card, signed_in_at)) = self.dial_target().await? else {
            return Ok(SessionEnd::Inactive);
        };
        bookclerk_config::register_secret(card.expose());
        let socket = tokio::select! {
            socket = endpoint.connect_clerk_socket(card.expose()) => socket,
            _ = shutdown.changed() => return Ok(SessionEnd::Shutdown),
        };
        drop(card);
        let socket = match socket {
            Ok(socket) => socket,
            Err(DialError::Refused(401)) => return self.sign_out(&signed_in_at).await,
            Err(err) => return Err(err.into()),
        };
        self.serve(socket, &signed_in_at, shutdown).await
    }

    /// Serves a welcomed socket: reads on connect, on `changed` naming the
    /// library topic, and every [`READ_POLL`]; sends the `copy.grant`
    /// frames this install's acquires ask for meanwhile.
    ///
    /// `signed_in_at` is the sign-in time of the card the socket was dialed
    /// with: a grant is asked only while that card is still the link's
    /// active one, so a session left over from a card signed out (or
    /// replaced by a new sign-in) never answers for the current card.
    async fn serve(
        &self,
        mut socket: OwnerSocket,
        signed_in_at: &str,
        shutdown: &mut watch::Receiver<bool>,
    ) -> anyhow::Result<SessionEnd> {
        // Only this install's own card reads books and takes copies.
        let books = self.holder == CardHolder::Install;
        let (asks_tx, mut asks) = mpsc::channel(copies::ASK_QUEUE);
        let _registered = books.then(|| copies::register(&self.library_id, asks_tx));
        // Frames sent and not yet answered, oldest first.
        let mut waiting: VecDeque<Asked> = VecDeque::new();
        let mut read: Option<Read> = None;
        // Read at once on connecting.
        let mut want_read = books;
        let mut next_read = tokio::time::Instant::now() + READ_POLL;
        // The person's own state: a pass at once on connecting, then on
        // the library's `person` topic, local commits and the poll.
        let mut commits = commit_signal::subscribe(CommitTopic::Person);
        let mut person: Option<(PersonPass, tokio::time::Instant)> = None;
        let mut want_person = true;
        let mut next_person = tokio::time::Instant::now() + PERSON_POLL;
        let mut person_not_before = tokio::time::Instant::now();
        // The person's Discover picks: looked at once on connecting, then
        // every check.
        let mut feed: Option<(linked_feed::FeedAsk, tokio::time::Instant)> = None;
        let mut next_feed = tokio::time::Instant::now();
        loop {
            let now = tokio::time::Instant::now();
            if person.is_none() && want_person && now >= person_not_before {
                want_person = false;
                next_person = now + PERSON_POLL;
                person_not_before = now + PERSON_GAP;
                commits.mark_seen();
                // The person's state goes only over the socket of the link
                // that holds it now: a relink since dials again.
                if !self.same_card(signed_in_at).await? {
                    let _ = socket.close(None).await;
                    return Ok(SessionEnd::Lost);
                }
                if let Some((pass, step)) =
                    PersonPass::start(&self.library, &self.library_id, self.holder).await?
                {
                    // Relinked between the check and the pass's read.
                    if pass.signed_in_at() != signed_in_at {
                        let _ = socket.close(None).await;
                        return Ok(SessionEnd::Lost);
                    }
                    person = self
                        .person_step(&mut socket, &mut waiting, pass, step)
                        .await?;
                }
            }
            if read.is_none() && want_read {
                want_read = false;
                next_read = tokio::time::Instant::now() + READ_POLL;
                read = Some(
                    self.start_read(&mut socket, window_read_stamp(), WindowCursor::start())
                        .await?,
                );
                waiting.push_back(Asked::Books);
            }
            // After the person pass, which binds the card's person link.
            if feed.is_none() && now >= next_feed {
                next_feed = now + linked_feed::FEED_CHECK;
                if !self.same_card(signed_in_at).await? {
                    let _ = socket.close(None).await;
                    return Ok(SessionEnd::Lost);
                }
                match self
                    .start_feed(&mut socket, &mut waiting, signed_in_at)
                    .await?
                {
                    FeedStart::Nothing => {}
                    FeedStart::Sent(ask, deadline) => feed = Some((ask, deadline)),
                    // Relinked between the check and the feed's read.
                    FeedStart::Relinked => {
                        let _ = socket.close(None).await;
                        return Ok(SessionEnd::Lost);
                    }
                }
            }
            // A patron link reads no books: no books deadline, or an
            // expired one would wake this loop without end.
            let read_deadline = match &read {
                Some(read) => Some(read.deadline),
                None => books.then_some(next_read),
            };
            let person_deadline = match &person {
                Some((_, deadline)) => *deadline,
                None if want_person => person_not_before,
                None => next_person,
            };
            let feed_deadline = feed.as_ref().map_or(next_feed, |(_, deadline)| *deadline);
            let deadline = read_deadline
                .map_or(person_deadline, |read| read.min(person_deadline))
                .min(feed_deadline);
            let message = tokio::select! {
                _ = shutdown.changed() => {
                    let _ = socket.close(None).await;
                    return Ok(SessionEnd::Shutdown);
                }
                () = tokio::time::sleep_until(deadline) => {
                    let now = tokio::time::Instant::now();
                    if person.as_ref().is_some_and(|(_, deadline)| now >= *deadline) {
                        anyhow::bail!("the library did not answer a person frame in time");
                    }
                    if feed.as_ref().is_some_and(|(_, deadline)| now >= *deadline) {
                        anyhow::bail!("the library did not answer a feed frame in time");
                    }
                    if person.is_none() && now >= next_person {
                        want_person = true;
                    }
                    if read_deadline.is_some_and(|deadline| now >= deadline) {
                        if read.take().is_some() {
                            anyhow::bail!("the library did not answer a page of books in time");
                        }
                        want_read = books;
                    }
                    continue;
                }
                () = commits.changed() => {
                    want_person = true;
                    continue;
                }
                Some(ask) = asks.recv() => {
                    if !self.same_card(signed_in_at).await? {
                        // Dropping the ask answers it with no copy; dial
                        // again with the link's current card, if any.
                        let _ = socket.close(None).await;
                        return Ok(SessionEnd::Lost);
                    }
                    send(&mut socket, ask.frame()).await?;
                    waiting.push_back(Asked::Grant(ask));
                    continue;
                }
                message = socket.next() => message,
            };
            let text = match message {
                Some(Ok(Message::Text(text))) => text,
                Some(Ok(Message::Close(frame))) => {
                    if frame.is_some_and(|frame| u16::from(frame.code) == CLOSE_UNAUTHORIZED) {
                        return self.sign_out(signed_in_at).await;
                    }
                    return Ok(SessionEnd::Lost);
                }
                // Pings are answered by the socket itself.
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => continue,
                Some(Ok(Message::Binary(_))) => {
                    anyhow::bail!("the library sent a binary frame");
                }
                Some(Err(err)) => {
                    return Err(err.into());
                }
                None => {
                    return Ok(SessionEnd::Lost);
                }
            };
            if text.len() > MAX_FRAME_BYTES {
                anyhow::bail!("the library sent a frame over the limit");
            }
            let Some(frame) = parse_library_frame(text.as_bytes()) else {
                anyhow::bail!("the library sent a frame this clerk cannot read");
            };
            match frame {
                LibraryFrame::Hello { .. } => {}
                LibraryFrame::Changed { topics } => {
                    if books && topics.contains(&ClerkTopic::Library) {
                        want_read = true;
                    }
                    if topics.contains(&ClerkTopic::Person) {
                        want_person = true;
                    }
                }
                LibraryFrame::PersonApplied { .. } => {
                    let (Some(Asked::Person(PersonAsk::Push { next, more })), Some((mut pass, _))) =
                        (waiting.pop_front(), person.take())
                    else {
                        anyhow::bail!("the library stored person records nobody pushed");
                    };
                    let step = pass.applied(&self.library, next, more).await?;
                    person = self
                        .person_step(&mut socket, &mut waiting, pass, step)
                        .await?;
                }
                LibraryFrame::PersonRecords {
                    records,
                    cursor,
                    more,
                } => {
                    let (Some(Asked::Person(PersonAsk::Pull { after })), Some((mut pass, _))) =
                        (waiting.pop_front(), person.take())
                    else {
                        anyhow::bail!("the library sent person records nobody pulled");
                    };
                    let step = pass
                        .records(&self.library, after, &records, cursor, more)
                        .await?;
                    person = self
                        .person_step(&mut socket, &mut waiting, pass, step)
                        .await?;
                }
                LibraryFrame::DiscoverCards {
                    cards,
                    refreshing: _,
                } => {
                    let (Some(Asked::Feed), Some((ask, _))) = (waiting.pop_front(), feed.take())
                    else {
                        anyhow::bail!("the library sent picks nobody asked for");
                    };
                    match linked_feed::finish(
                        &self.library,
                        &self.library_id,
                        self.holder,
                        &ask,
                        &cards,
                    )
                    .await
                    {
                        Ok(Some(stored)) => {
                            tracing::debug!(
                                library_id = %self.library_id,
                                stored,
                                "traded Discover picks with the library"
                            );
                            self.rank(ask.person).await;
                        }
                        Ok(None) => {}
                        Err(err) => tracing::warn!(
                            library_id = %self.library_id,
                            error = %err,
                            "could not store the library's Discover picks; trying again later"
                        ),
                    }
                }
                LibraryFrame::BooksPage { after, works, next } => {
                    let (Some(Asked::Books), Some(mut current)) =
                        (waiting.pop_front(), read.take())
                    else {
                        anyhow::bail!("the library sent a page nobody asked for");
                    };
                    if after != current.after {
                        anyhow::bail!("the library answered for another page");
                    }
                    current.stored += record_window_page(
                        &self.library,
                        &self.library_id,
                        &current.seen_at,
                        &works,
                    )
                    .await?;
                    // Signed out while the page was on its way: what the
                    // read wrote goes with the card.
                    if !self.still_active().await? {
                        self.discard(&current).await;
                        return Ok(SessionEnd::Inactive);
                    }
                    match next {
                        // The frame's parser refuses a `next` that does
                        // not sort after `after`, so every read ends.
                        Some(next) => {
                            if current.pages >= MAX_PAGES_PER_READ {
                                anyhow::bail!("the library kept paging");
                            }
                            current.after = next.clone();
                            current.pages += 1;
                            current.deadline = tokio::time::Instant::now() + PAGE_TIMEOUT;
                            send(&mut socket, ClerkFrame::Books { after: next }).await?;
                            waiting.push_back(Asked::Books);
                            read = Some(current);
                        }
                        None => self.finish(current).await?,
                    }
                }
                LibraryFrame::CopyGranted(granted) => {
                    let Some(Asked::Grant(ask)) = waiting.pop_front() else {
                        anyhow::bail!("the library sent a copy nobody asked for");
                    };
                    if !ask.answered_by(&granted) {
                        anyhow::bail!("the library granted a copy of another edition");
                    }
                    // Signed in again (or out) while the grant was on its
                    // way: it was granted to the old card, so it is not
                    // used. Dropping the ask answers it with no copy.
                    if !self.same_card(signed_in_at).await? {
                        let _ = socket.close(None).await;
                        return Ok(SessionEnd::Lost);
                    }
                    // The acquire may have stopped waiting; then the copy
                    // goes unused.
                    let _ = ask.reply.send(Some(*granted));
                }
                LibraryFrame::Error { code } => match waiting.pop_front() {
                    Some(Asked::Books) => {
                        read = None;
                        tracing::debug!(
                            library_id = %self.library_id,
                            ?code,
                            "the library could not answer a page of books; reading again later"
                        );
                        next_read = tokio::time::Instant::now() + ERROR_RETRY;
                    }
                    // A library that does not know `languages` yet refuses
                    // the whole frame: ask again without them.
                    Some(Asked::Grant(mut ask))
                        if code == ClerkSocketError::Invalid && !ask.languages.is_empty() =>
                    {
                        if !self.same_card(signed_in_at).await? {
                            let _ = socket.close(None).await;
                            return Ok(SessionEnd::Lost);
                        }
                        ask.languages.clear();
                        send(&mut socket, ask.frame()).await?;
                        waiting.push_back(Asked::Grant(ask));
                    }
                    Some(Asked::Grant(ask)) => {
                        tracing::debug!(
                            library_id = %self.library_id,
                            ?code,
                            "the library granted no copy"
                        );
                        let _ = ask.reply.send(None);
                    }
                    Some(Asked::Person(_)) => {
                        person = None;
                        tracing::debug!(
                            library_id = %self.library_id,
                            ?code,
                            "the library could not exchange the person's records; trying again later"
                        );
                        want_person = true;
                        person_not_before = tokio::time::Instant::now() + ERROR_RETRY;
                    }
                    Some(Asked::Feed) => {
                        feed = None;
                        tracing::debug!(
                            library_id = %self.library_id,
                            ?code,
                            "the library could not trade Discover picks; trying again later"
                        );
                        next_feed = tokio::time::Instant::now() + ERROR_RETRY;
                    }
                    None => anyhow::bail!("the library answered a frame nobody sent"),
                },
            }
        }
    }

    /// Sends the person's feed when the card's link is due.
    ///
    /// # Arguments
    ///
    /// * `signed_in_at` - The sign-in the socket was opened for: a feed
    ///   read for another one is not sent on it.
    ///
    /// # Returns
    ///
    /// The exchange and its answer's deadline, nothing when nothing was
    /// sent, or that the card was signed in again. A feed that cannot be
    /// read here is logged and skipped, so the socket's other work goes
    /// on.
    ///
    /// # Errors
    ///
    /// Returns an error when the frame cannot be sent.
    async fn start_feed(
        &self,
        socket: &mut OwnerSocket,
        waiting: &mut VecDeque<Asked>,
        signed_in_at: &str,
    ) -> anyhow::Result<FeedStart> {
        let (ask, frame, stale) =
            match linked_feed::start(&self.library, &self.library_id, self.holder).await {
                Ok(Some(start)) => start,
                Ok(None) => return Ok(FeedStart::Nothing),
                Err(err) => {
                    tracing::warn!(
                        library_id = %self.library_id,
                        error = %err,
                        "could not read the person's Discover picks; trying again later"
                    );
                    return Ok(FeedStart::Nothing);
                }
            };
        if ask.signed_in_at() != signed_in_at {
            return Ok(FeedStart::Relinked);
        }
        if stale {
            self.rank(ask.person).await;
        }
        send(socket, frame).await?;
        waiting.push_back(Asked::Feed);
        Ok(FeedStart::Sent(
            ask,
            tokio::time::Instant::now() + PAGE_TIMEOUT,
        ))
    }

    /// Queues `person`'s Discover ranking, when this reader has a daemon.
    async fn rank(&self, person: i64) {
        if let Some(daemon) = &self.daemon {
            crate::node_api::host_linked_feed::queue_rank(daemon, person).await;
        }
    }

    /// Carries out one step of a person pass: sends its frame and keeps
    /// the pass waiting for the answer, or ends it.
    ///
    /// # Returns
    ///
    /// The pass and its answer's deadline, or `None` once it is over.
    async fn person_step(
        &self,
        socket: &mut OwnerSocket,
        waiting: &mut VecDeque<Asked>,
        pass: PersonPass,
        step: Step,
    ) -> anyhow::Result<Option<(PersonPass, tokio::time::Instant)>> {
        match step {
            Step::Send(frame, ask) => {
                send(socket, frame).await?;
                waiting.push_back(Asked::Person(ask));
                Ok(Some((pass, tokio::time::Instant::now() + PAGE_TIMEOUT)))
            }
            Step::Done => Ok(None),
        }
    }

    /// Asks for the first page of a read.
    async fn start_read(
        &self,
        socket: &mut OwnerSocket,
        seen_at: String,
        after: WindowCursor,
    ) -> anyhow::Result<Read> {
        send(
            socket,
            ClerkFrame::Books {
                after: after.clone(),
            },
        )
        .await?;
        Ok(Read {
            seen_at,
            after,
            pages: 1,
            stored: 0,
            deadline: tokio::time::Instant::now() + PAGE_TIMEOUT,
        })
    }

    /// Ends a complete read: drops the rows it no longer named.
    async fn finish(&self, read: Read) -> anyhow::Result<()> {
        let dropped = finish_window_read(&self.library, &self.library_id, &read.seen_at).await?;
        if !self.still_active().await? {
            self.discard(&read).await;
            return Ok(());
        }
        tracing::debug!(
            library_id = %self.library_id,
            stored = read.stored,
            dropped,
            "read the books the library holds for this install's person"
        );
        if read.stored > 0 || dropped > 0 {
            crate::live::poke(LiveTopic::Libraries);
        }
        Ok(())
    }

    /// Drops what `read` wrote, for a link signed out while it ran (the
    /// sign-out's own clear may have run before the read's last write). A
    /// read cut short for any other reason is left as it is: its rows
    /// (re-stamped or new) are kept until the next complete read, which
    /// drops what it no longer names. A failure is only logged.
    async fn discard(&self, read: &Read) {
        if let Err(err) = discard_window_read(&self.library, &self.library_id, &read.seen_at).await
        {
            tracing::warn!(
                library_id = %self.library_id,
                error = %err,
                "could not drop an unfinished read of the library's books"
            );
        }
    }

    /// True while the link is active here with the card signed in at
    /// `signed_in_at`.
    async fn same_card(&self, signed_in_at: &str) -> anyhow::Result<bool> {
        Ok(match self.holder {
            CardHolder::Install => load_clerk_link(&self.library, &self.library_id)
                .await?
                .is_some_and(|link| link.is_active() && link.created_at == signed_in_at),
            CardHolder::Patron(user_id) => {
                load_patron_link(&self.library, &self.library_id, user_id)
                    .await?
                    .is_some_and(|link| link.is_active() && link.created_at == signed_in_at)
            }
        })
    }

    /// True while the link is still active here.
    async fn still_active(&self) -> anyhow::Result<bool> {
        Ok(load_clerk_link(&self.library, &self.library_id)
            .await?
            .is_some_and(|link| link.is_active()))
    }
}

/// Sends one clerk frame.
async fn send(socket: &mut OwnerSocket, frame: ClerkFrame) -> anyhow::Result<()> {
    tokio::time::timeout(
        Duration::from_secs(10),
        socket.send(Message::Text(frame.encode().into())),
    )
    .await
    .map_err(|_| anyhow::anyhow!("the library did not take a frame in time"))??;
    Ok(())
}
