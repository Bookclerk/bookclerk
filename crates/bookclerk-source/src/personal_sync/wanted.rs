//! The wishlist side of a personal-state sync: an account's want-to-read
//! list and its patron's wishlist kept as one, the later change winning
//! (`docs/adr/store-personal-state.md`, decision 13).
//!
//! `store_wanted_titles` holds what both sides last agreed on. A title only
//! one side has is new when no entry is recorded for it, and a removal by
//! the other side when one is.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bookclerk_library::{
    LibraryError, LibraryStore, LinkedWish, SourceScope, WantedLink, WantedTitleOutcome,
};
use bookclerk_plugin_abi::{
    PersonalFields, PersonalMatch, PersonalStateChange, PersonalStateEntry, PersonalTitleRef,
    PersonalWriteStatus, ReadingStatus, WantedTitle, MAX_PERSONAL_STATE_BATCH,
};

use super::{
    library_error, paced, still_on, wait_out, PersonalSyncSummary, MAX_PACED_RETRIES,
    MAX_READ_PAGES,
};
use crate::{ContentSource, PersonalStateQuery, PersonalStateSupport, Result, SourceError};

/// Most pages of a want-to-read list one sync follows (at most
/// [`bookclerk_plugin_abi::MAX_WANTED_TITLES`] titles each); what lies
/// beyond is not read.
const MAX_WANTED_PAGES: usize = 200;

/// The one field the wishlist sync reads and writes.
const SHELF: PersonalFields = PersonalFields {
    position: false,
    finished: false,
    ratings: false,
    review: false,
    reading_status: true,
    reading_dates: false,
};

/// The account whose list is synced.
#[derive(Clone, Copy)]
pub(super) struct WantedSync<'a> {
    /// The library.
    pub(super) library: &'a LibraryStore,
    /// The account's storefront.
    pub(super) source: &'a dyn ContentSource,
    /// The storefront's scope over the library.
    pub(super) scope: &'a SourceScope,
    /// The store account.
    pub(super) account_id: &'a str,
    /// The patron the run started for.
    pub(super) user_id: i64,
}

/// A title to look up on the store's shelves, and what to do with it there.
struct Asked<'a> {
    /// The id the store answers the title under.
    product_id: &'a str,
    /// The store's own reference, when known.
    store_ref: &'a str,
    /// Identifiers to find it by when `store_ref` is empty.
    identifiers: &'a [bookclerk_plugin_abi::Identifier],
}

/// Whether the store can be asked and told which shelf a title is on, which
/// is how a wish reaches its want-to-read list.
fn can_list(support: &PersonalStateSupport) -> bool {
    support.matching == PersonalMatch::Identifiers
        && support.reads.reading_status
        && support.writes.reading_status
}

impl WantedSync<'_> {
    /// Syncs the whole list and the whole wishlist: titles new to the list
    /// become wishes, wishes whose title left the list are cancelled, and
    /// then the patron's own changes go to the store.
    ///
    /// # Arguments
    ///
    /// * `summary` - Counts what changed.
    ///
    /// # Returns
    ///
    /// `false` when the account's sync was switched off (or its patron
    /// changed) before the end.
    ///
    /// # Errors
    ///
    /// Returns the store's error or the database error. What was carried
    /// before it stays, and nothing counts as removed from a list that was
    /// not read to its end.
    pub(super) async fn whole(&self, summary: &mut PersonalSyncSummary) -> Result<bool> {
        // Before the links, so a wish made in between is never one of these.
        let seen = self
            .library
            .open_wish_uuids(self.user_id)
            .await
            .map_err(library_error)?;
        let mut links = self.links().await?;
        let mut gone: Vec<String> = links
            .iter()
            .filter(|(_, link)| link.listed)
            .map(|(store_ref, _)| store_ref.clone())
            .collect();
        // Listed titles whose wish the patron cancelled, for a title the
        // store's side puts back.
        let mut cancelled: HashMap<String, WantedTitle> = HashMap::new();
        let mut cursor = String::new();
        let mut ended = false;
        for _ in 0..MAX_WANTED_PAGES {
            let Some(page) = paced(|| {
                self.source
                    .list_wanted_titles(self.scope, self.account_id, &cursor)
            })
            .await?
            else {
                return Ok(true);
            };
            if !self.still_on().await? {
                return Ok(false);
            }
            for title in page.titles {
                gone.retain(|store_ref| *store_ref != title.store_ref);
                match links.get_mut(&title.store_ref) {
                    None => {
                        let Some(link) = self.wish_for(&title, summary).await? else {
                            return Ok(true);
                        };
                        links.insert(title.store_ref, link);
                    }
                    Some(link) => {
                        if !link.listed {
                            link.listed = true;
                            let wish = match &link.wish {
                                LinkedWish::Open { uuid } | LinkedWish::Cancelled { uuid, .. } => {
                                    Some(uuid.as_str())
                                }
                                LinkedWish::None => None,
                            };
                            self.record(&title.store_ref, wish, true).await?;
                        }
                        if matches!(link.wish, LinkedWish::Cancelled { .. }) {
                            cancelled.insert(title.store_ref.clone(), title);
                        }
                    }
                }
            }
            if page.next_cursor.is_empty() {
                ended = true;
                break;
            }
            cursor = page.next_cursor;
        }
        if ended {
            if !self.carry_unlisted(&gone, &links, &seen, summary).await? {
                return Ok(false);
            }
        } else {
            tracing::warn!(
                source = %self.source.id(),
                pages = MAX_WANTED_PAGES,
                "the store's want-to-read list is longer than one sync reads; the rest is left out"
            );
        }
        self.carry_wishes(None, &cancelled, summary).await
    }

    /// Carries the patron's own change of their wish for `work_id` to the
    /// store, without reading its list.
    ///
    /// # Arguments
    ///
    /// * `work_id` - The work (`works.id`).
    /// * `summary` - Counts what changed.
    ///
    /// # Returns
    ///
    /// As [`Self::whole`].
    ///
    /// # Errors
    ///
    /// Returns the store's error or the database error.
    pub(super) async fn one_work(
        &self,
        work_id: &str,
        summary: &mut PersonalSyncSummary,
    ) -> Result<bool> {
        self.carry_wishes(Some(work_id), &HashMap::new(), summary)
            .await
    }

    /// The account's recorded entries.
    async fn links(&self) -> Result<BTreeMap<String, WantedLink>> {
        self.library
            .wanted_links(self.source.plugin_key(), self.account_id, self.user_id)
            .await
            .map_err(library_error)
    }

    /// Whether the run may still write ([`still_on`]).
    async fn still_on(&self) -> Result<bool> {
        still_on(
            self.library,
            self.source.plugin_key(),
            self.account_id,
            self.user_id,
        )
        .await
    }

    /// Records entry `store_ref` ([`LibraryStore::record_wanted_link`]).
    async fn record(&self, store_ref: &str, wish: Option<&str>, listed: bool) -> Result<()> {
        self.library
            .record_wanted_link(
                self.source.plugin_key(),
                self.account_id,
                store_ref,
                wish,
                listed,
            )
            .await
            .map_err(library_error)
    }

    /// Forgets the entries `store_refs`.
    async fn forget(&self, store_refs: &[String]) -> Result<()> {
        self.library
            .forget_wanted_titles(self.source.plugin_key(), self.account_id, store_refs)
            .await
            .map_err(library_error)
    }

    /// Wishes for a listed title and records its entry.
    ///
    /// # Returns
    ///
    /// The entry; `None` when the patron has no identity a wish can belong
    /// to. Nothing is recorded then, as they may get one later.
    async fn wish_for(
        &self,
        title: &WantedTitle,
        summary: &mut PersonalSyncSummary,
    ) -> Result<Option<WantedLink>> {
        let uuid = match self
            .library
            .wish_for_wanted_title(self.user_id, title, self.source.plugin_key())
            .await
        {
            Ok(WantedTitleOutcome::Wished(uuid)) => {
                summary.wished += 1;
                Some(uuid)
            }
            Ok(WantedTitleOutcome::AlreadyWished(uuid)) => Some(uuid),
            Ok(WantedTitleOutcome::Held) => None,
            Ok(WantedTitleOutcome::NoIdentity) => return Ok(None),
            // A title no listing can carry never will be one.
            Err(LibraryError::Invalid(reason)) => {
                tracing::debug!(source = %self.source.id(), reason, "a wanted title names no work");
                None
            }
            Err(err) => return Err(library_error(err)),
        };
        self.record(&title.store_ref, uuid.as_deref(), true).await?;
        Ok(Some(WantedLink {
            wish: uuid.map_or(LinkedWish::None, |uuid| LinkedWish::Open { uuid }),
            listed: true,
        }))
    }

    /// Carries titles that left the store's list: their wishes are
    /// cancelled. A store that answers a title's shelf is asked first, so a
    /// title its list merely left out keeps its wish; any other store is
    /// taken at its list's word, which holds every title or fails.
    ///
    /// # Arguments
    ///
    /// * `gone` - The references that left the list.
    /// * `links` - The account's entries.
    /// * `seen` - The patron's wishes before `links` was read; one made since
    ///   stays.
    /// * `summary` - Counts what changed.
    ///
    /// # Returns
    ///
    /// As [`Self::whole`].
    async fn carry_unlisted(
        &self,
        gone: &[String],
        links: &BTreeMap<String, WantedLink>,
        seen: &BTreeSet<String>,
        summary: &mut PersonalSyncSummary,
    ) -> Result<bool> {
        let support = self.source.personal_state_support();
        let asks = support.matching == PersonalMatch::Identifiers && support.reads.reading_status;
        for part in gone.chunks(MAX_PERSONAL_STATE_BATCH) {
            let shelves = if asks {
                let asked: Vec<Asked<'_>> = part.iter().map(|r| known(r)).collect();
                Some(self.shelves(&asked).await?)
            } else {
                None
            };
            if !self.still_on().await? {
                return Ok(false);
            }
            let mut off = Vec::new();
            for store_ref in part {
                let left = shelves.as_ref().is_none_or(|shelves| {
                    shelves.get(store_ref).is_some_and(|entry| {
                        !matches!(
                            entry.reading_status,
                            ReadingStatus::WantToRead | ReadingStatus::Unknown
                        )
                    })
                });
                if !left {
                    continue;
                }
                if let Some(LinkedWish::Open { uuid }) = links.get(store_ref).map(|l| &l.wish) {
                    let cancelled = self
                        .library
                        .unwish_wanted_title(self.user_id, uuid, seen, self.source.plugin_key())
                        .await
                        .map_err(library_error)?;
                    summary.unwished += usize::from(cancelled);
                }
                off.push(store_ref.clone());
            }
            self.forget(&off).await?;
        }
        Ok(true)
    }

    /// Carries the patron's own changes to the store: cancelled wishes come
    /// off its list and new ones go on it. A cancelled wish for a work the
    /// library holds leaves the store's list as it is. Does nothing for a
    /// store that takes no shelf.
    ///
    /// # Arguments
    ///
    /// * `work_id` - Only this work's wishes; `None` for all.
    /// * `listed` - The titles on the store's list whose wish was
    ///   cancelled, by reference, when the list was read.
    /// * `summary` - Counts what changed.
    ///
    /// # Returns
    ///
    /// As [`Self::whole`].
    async fn carry_wishes(
        &self,
        work_id: Option<&str>,
        listed: &HashMap<String, WantedTitle>,
        summary: &mut PersonalSyncSummary,
    ) -> Result<bool> {
        if !can_list(&self.source.personal_state_support()) {
            return Ok(true);
        }
        // Read anew: the first half of the run changed them.
        let links = self.links().await?;
        let mut cancelled: Vec<(&String, &String, Option<u64>)> = Vec::new();
        let mut never_listed = Vec::new();
        for (store_ref, link) in &links {
            let LinkedWish::Cancelled {
                work_id: of, at_ms, ..
            } = &link.wish
            else {
                continue;
            };
            if work_id.is_some_and(|only| only != of) {
                continue;
            }
            if link.listed {
                cancelled.push((store_ref, of, *at_ms));
            } else {
                never_listed.push(store_ref.clone());
            }
        }
        self.forget(&never_listed).await?;
        let works: Vec<String> = cancelled.iter().map(|(_, of, _)| (*of).clone()).collect();
        let held = self
            .library
            .held_works(&works)
            .await
            .map_err(library_error)?;
        let mut taken_back: Vec<(&String, Option<u64>)> = Vec::new();
        for (store_ref, of, at_ms) in cancelled {
            if held.contains(of) {
                // From now on an entry that made no wish, so it is not
                // taken off either once the library no longer holds it.
                self.record(store_ref, None, true).await?;
            } else {
                taken_back.push((store_ref, at_ms));
            }
        }
        for part in taken_back.chunks(MAX_PERSONAL_STATE_BATCH) {
            if !self.take_off(part, listed, summary).await? {
                return Ok(false);
            }
        }
        let wishes = self
            .library
            .wishes_to_list(
                self.source.plugin_key(),
                self.account_id,
                self.user_id,
                work_id,
            )
            .await
            .map_err(library_error)?;
        for part in wishes.chunks(MAX_PERSONAL_STATE_BATCH) {
            if !self.put_on(part, &links, summary).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Takes titles whose wish was cancelled off the store's list, unless
    /// the store's side changed later: that title is wished for again.
    async fn take_off(
        &self,
        part: &[(&String, Option<u64>)],
        listed: &HashMap<String, WantedTitle>,
        summary: &mut PersonalSyncSummary,
    ) -> Result<bool> {
        let asked: Vec<Asked<'_>> = part.iter().map(|(r, _)| known(r)).collect();
        let shelves = self.shelves(&asked).await?;
        if !self.still_on().await? {
            return Ok(false);
        }
        let mut moved = Vec::new();
        let mut changes = Vec::new();
        for (store_ref, cancelled_at) in part {
            let Some(entry) = shelves.get(*store_ref) else {
                continue;
            };
            match entry.reading_status {
                ReadingStatus::WantToRead => {}
                ReadingStatus::Unknown => continue,
                // Off the list already, or on a shelf the patron moved it
                // to, which is not the wish's to clear.
                ReadingStatus::None
                | ReadingStatus::Reading
                | ReadingStatus::Read
                | ReadingStatus::DidNotFinish => {
                    moved.push((*store_ref).clone());
                    continue;
                }
            }
            let store_later = entry
                .reading_status_changed_at_unix_ms
                .zip(*cancelled_at)
                .is_some_and(|(store, here)| store > here);
            if store_later {
                // A run that did not read the list leaves it to the next
                // one that does.
                if let Some(title) = listed.get(*store_ref) {
                    self.wish_for(title, summary).await?;
                }
                continue;
            }
            changes.push(shelve(store_ref, store_ref, ReadingStatus::None));
        }
        self.forget(&moved).await?;
        self.send(&changes, summary, |_| None, &mut Vec::new())
            .await
    }

    /// Puts wishes on the store's want-to-read list. One the store has on
    /// another shelf stays there, and one it cannot find is tried again on
    /// the next run. A wish cancelled while its title was being put on the
    /// list comes off it again at once: the store's time for the shelf would
    /// otherwise be this sync's own, later than the cancel, and read as the
    /// patron wanting the title after all.
    async fn put_on(
        &self,
        part: &[bookclerk_library::WishToList],
        links: &BTreeMap<String, WantedLink>,
        summary: &mut PersonalSyncSummary,
    ) -> Result<bool> {
        let asked: Vec<Asked<'_>> = part
            .iter()
            .map(|wish| Asked {
                product_id: &wish.work_id,
                store_ref: "",
                identifiers: &wish.identifiers,
            })
            .collect();
        let shelves = self.shelves(&asked).await?;
        if !self.still_on().await? {
            return Ok(false);
        }
        let mut changes = Vec::new();
        for wish in part {
            let Some(entry) = shelves.get(&wish.work_id) else {
                continue;
            };
            let Some(store_ref) = entry.store_ref.as_deref().filter(|r| !r.is_empty()) else {
                continue;
            };
            // Another work's wish already stands for the store's entry.
            if matches!(
                links.get(store_ref).map(|link| &link.wish),
                Some(LinkedWish::Open { .. })
            ) {
                continue;
            }
            match entry.reading_status {
                ReadingStatus::None => {
                    changes.push(shelve(&wish.work_id, store_ref, ReadingStatus::WantToRead));
                }
                ReadingStatus::WantToRead => {
                    self.record(store_ref, Some(&wish.uuid), true).await?;
                }
                ReadingStatus::Reading | ReadingStatus::Read | ReadingStatus::DidNotFinish => {
                    self.record(store_ref, Some(&wish.uuid), false).await?;
                }
                ReadingStatus::Unknown => {}
            }
        }
        let uuids: HashMap<&str, &str> = part
            .iter()
            .map(|wish| (wish.work_id.as_str(), wish.uuid.as_str()))
            .collect();
        let mut listed = Vec::new();
        let sent = self
            .send(
                &changes,
                summary,
                |product_id| uuids.get(product_id).copied(),
                &mut listed,
            )
            .await;
        // Before a stop part-way is reported, since what was put on stays.
        let wishes: Vec<String> = listed.iter().map(|(_, uuid)| uuid.clone()).collect();
        let cancelled = self
            .library
            .cancelled_wishes(&wishes)
            .await
            .map_err(library_error)?;
        let undo: Vec<PersonalStateChange> = listed
            .iter()
            .filter(|(_, uuid)| cancelled.contains(uuid))
            .map(|(store_ref, _)| shelve(store_ref, store_ref, ReadingStatus::None))
            .collect();
        let undone = self.send(&undo, summary, |_| None, &mut Vec::new()).await;
        Ok(sent? && undone?)
    }

    /// The store's shelf for each of `asked` (at most
    /// [`MAX_PERSONAL_STATE_BATCH`]), by product id; a title the store
    /// cannot find is left out.
    async fn shelves(&self, asked: &[Asked<'_>]) -> Result<HashMap<String, PersonalStateEntry>> {
        let mut found = HashMap::new();
        if asked.is_empty() {
            return Ok(found);
        }
        let mut query = PersonalStateQuery {
            product_ids: asked.iter().map(|t| t.product_id.to_owned()).collect(),
            fields: SHELF,
            titles: asked
                .iter()
                .map(|t| PersonalTitleRef {
                    product_id: t.product_id.to_owned(),
                    identifiers: t.identifiers.to_vec(),
                    store_ref: t.store_ref.to_owned(),
                })
                .collect(),
            ..PersonalStateQuery::default()
        };
        for _ in 0..MAX_READ_PAGES {
            let Some(page) = paced(|| {
                self.source
                    .read_personal_state(self.scope, self.account_id, &query)
            })
            .await?
            else {
                return Ok(found);
            };
            for entry in page.entries {
                found.insert(entry.product_id.clone(), entry);
            }
            if page.next_cursor.is_empty() {
                return Ok(found);
            }
            query.cursor = page.next_cursor;
        }
        Err(SourceError::Api(format!(
            "the store's personal-state read did not end within {MAX_READ_PAGES} pages"
        )))
    }

    /// Sends shelf changes and records each outcome. When the store stops
    /// part-way to slow the sync down, what it did not save is sent again
    /// after the wait it named, as `send_batch` does. A wish cancelled
    /// before its change goes out is left out.
    ///
    /// # Arguments
    ///
    /// * `changes` - The changes, at most [`MAX_PERSONAL_STATE_BATCH`].
    /// * `summary` - Counts the outcomes.
    /// * `wish_of` - The wish a change puts on the list, by product id;
    ///   `None` for one that takes a title off.
    /// * `put` - Takes each entry put on the list: the store's reference and
    ///   the wish it stands for.
    ///
    /// # Returns
    ///
    /// As [`Self::whole`].
    ///
    /// # Errors
    ///
    /// Returns the store's error, the reason it stopped part-way, or the
    /// database error. The outcomes it gave are recorded first; the rest
    /// goes with the next run.
    async fn send<'w>(
        &self,
        changes: &[PersonalStateChange],
        summary: &mut PersonalSyncSummary,
        wish_of: impl Fn(&str) -> Option<&'w str>,
        put: &mut Vec<(String, String)>,
    ) -> Result<bool> {
        summary.pushed += changes.len();
        let mut left = changes.to_vec();
        let mut waits = 0;
        while !left.is_empty() {
            if !self.still_on().await? {
                return Ok(false);
            }
            let wishes: Vec<String> = left
                .iter()
                .filter_map(|change| wish_of(&change.entry.product_id))
                .map(str::to_owned)
                .collect();
            let cancelled = self
                .library
                .cancelled_wishes(&wishes)
                .await
                .map_err(library_error)?;
            let all = left.len();
            left.retain(|change| {
                wish_of(&change.entry.product_id).is_none_or(|uuid| !cancelled.contains(uuid))
            });
            summary.pushed = summary.pushed.saturating_sub(all - left.len());
            if left.is_empty() {
                break;
            }
            let reply = paced(|| {
                self.source
                    .write_personal_state(self.scope, self.account_id, &left)
            })
            .await?;
            let outcomes: HashMap<&str, PersonalWriteStatus> = reply
                .outcomes
                .iter()
                .map(|outcome| (outcome.product_id.as_str(), outcome.status))
                .collect();
            let sent = left.len();
            let mut unsaved = Vec::new();
            for change in left {
                let product_id = change.entry.product_id.as_str();
                let store_ref = change.entry.store_ref.as_deref().unwrap_or_default();
                let wish = wish_of(product_id);
                match outcomes
                    .get(product_id)
                    .copied()
                    .unwrap_or(PersonalWriteStatus::Unknown)
                {
                    PersonalWriteStatus::Applied => {
                        summary.applied += 1;
                        match wish {
                            Some(uuid) => {
                                self.record(store_ref, Some(uuid), true).await?;
                                put.push((store_ref.to_owned(), uuid.to_owned()));
                            }
                            None => self.forget(&[store_ref.to_owned()]).await?,
                        }
                    }
                    // Not sent again until the patron changes the wish: a
                    // title the store keeps listed stands for no wish from
                    // now on.
                    PersonalWriteStatus::Refused => {
                        summary.refused += 1;
                        self.record(store_ref, wish, wish.is_none()).await?;
                    }
                    PersonalWriteStatus::Failed | PersonalWriteStatus::Unknown => {
                        unsaved.push(change);
                    }
                }
            }
            if unsaved.len() < sent {
                waits = 0;
            }
            match reply.stop {
                Some(SourceError::RateLimited(wait))
                    if !unsaved.is_empty() && waits < MAX_PACED_RETRIES =>
                {
                    waits += 1;
                    wait_out(wait, waits).await;
                    left = unsaved;
                }
                stop => {
                    summary.failed += unsaved.len();
                    return stop.map_or(Ok(true), Err);
                }
            }
        }
        Ok(true)
    }
}

/// A title asked for by the store's own reference.
fn known(store_ref: &str) -> Asked<'_> {
    Asked {
        product_id: store_ref,
        store_ref,
        identifiers: &[],
    }
}

/// The change that puts `store_ref` on `shelf`, answered under
/// `product_id`.
fn shelve(product_id: &str, store_ref: &str, shelf: ReadingStatus) -> PersonalStateChange {
    PersonalStateChange {
        fields: SHELF,
        entry: PersonalStateEntry {
            product_id: product_id.to_owned(),
            store_ref: Some(store_ref.to_owned()),
            reading_status: shelf,
            ..PersonalStateEntry::default()
        },
    }
}

#[cfg(test)]
#[path = "wanted_tests.rs"]
mod tests;
