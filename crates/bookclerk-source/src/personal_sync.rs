//! Store personal-state sync of one store account
//! (`docs/adr/store-personal-state.md`): reads the linked patron's titles
//! here, asks the store for its side, merges field by field against the
//! last agreed baseline, writes what the store won, sends what Bookclerk
//! won, and records the new baselines. For a store that lists the titles
//! its patron wants to read, a sync of the whole account then puts the ones
//! the library lacks on that patron's wishlist.
//!
//! It runs on the node that runs the account's storefront, after a scan of
//! the account and from the daemon's `personal_sync` job.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use bookclerk_library::{
    plan_work_titles, LibraryStore, PersonalBaseline, PersonalPull, PersonalSyncRun,
    PersonalSyncTarget, PersonalTitle, PulledFields, SourceScope, StoreTerms, TitlePlan,
    TitleSides, WantedTitleOutcome,
};
use bookclerk_plugin_abi::{
    any_personal_field, PersonalFields, PersonalMatch, PersonalStateChange, PersonalStateEntry,
    PersonalTitleRef, PersonalWriteOutcome, PersonalWriteStatus, MAX_PERSONAL_STATE_BATCH,
};

use crate::{ContentSource, PersonalStateQuery, PersonalStateSupport, Result, SourceError};

/// Most pages one read of one batch of titles follows, so a store whose
/// cursors never end cannot hold the sync.
const MAX_READ_PAGES: usize = 20;

/// Most pages of a want-to-read list one sync follows (at most
/// [`bookclerk_plugin_abi::MAX_WANTED_TITLES`] titles each); what lies
/// beyond is not read.
const MAX_WANTED_PAGES: usize = 200;

/// What one sync run of one account did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PersonalSyncSummary {
    /// Titles the account holds.
    pub titles: usize,
    /// Titles where a store value was written here.
    pub pulled: usize,
    /// Titles sent to the store.
    pub pushed: usize,
    /// Titles the store applied.
    pub applied: usize,
    /// Titles the store refused. Bookclerk keeps the patron's value and
    /// does not send it again until it changes.
    pub refused: usize,
    /// Titles whose write failed (retried on the next run).
    pub failed: usize,
    /// Titles of the store's want-to-read list put on the patron's
    /// wishlist.
    pub wished: usize,
    /// Why nothing ran, when nothing did.
    pub skipped: Option<&'static str>,
}

/// Syncs `account_id`'s patron state with the store.
///
/// Does nothing for a store that declares no personal-state fields, an
/// account whose sync is off, or one with no single linked patron. A
/// failure is recorded on the account's sync row as well as returned.
///
/// # Arguments
///
/// * `library` - The library.
/// * `source` - The account's storefront.
/// * `scope` - The storefront's scope over the library.
/// * `account_id` - The store account.
/// * `work_id` - Sync only this work's titles (after a patron edited it or
///   opened it to play); `None` syncs every title the account holds.
///
/// # Errors
///
/// Returns the store's error (for example
/// [`SourceError::RateLimited`]) or the database error.
pub async fn sync_personal_state(
    library: &LibraryStore,
    source: &dyn ContentSource,
    scope: &SourceScope,
    account_id: &str,
    work_id: Option<&str>,
) -> Result<PersonalSyncSummary> {
    sync_with_store(library, source, scope, account_id, work_id, None).await
}

/// Syncs one work's patron state with the store before a play session
/// opens.
///
/// Works as [`sync_personal_state`] for `work_id`, except that once
/// `opened` is set (the player gave up waiting and opened the session at
/// Bookclerk's position) the run no longer pulls the store's position:
/// the session plays from where it opened, and its reports would
/// overwrite a pulled position anyway. The position keeps its old
/// baseline, so the next run merges it again.
///
/// # Arguments
///
/// * `library` - The library.
/// * `source` - The account's storefront.
/// * `scope` - The storefront's scope over the library.
/// * `account_id` - The store account.
/// * `work_id` - The work being opened.
/// * `opened` - Set by the player once the session opened without this
///   run.
///
/// # Errors
///
/// As [`sync_personal_state`].
pub async fn sync_personal_state_before_play(
    library: &LibraryStore,
    source: &dyn ContentSource,
    scope: &SourceScope,
    account_id: &str,
    work_id: &str,
    opened: &AtomicBool,
) -> Result<PersonalSyncSummary> {
    sync_with_store(
        library,
        source,
        scope,
        account_id,
        Some(work_id),
        Some(opened),
    )
    .await
}

/// The account-level run behind [`sync_personal_state`] and
/// [`sync_personal_state_before_play`].
///
/// # Arguments
///
/// * `library`, `source`, `scope`, `account_id`, `work_id` - As
///   [`sync_personal_state`].
/// * `opened` - When set, a play session already opened at Bookclerk's
///   position: the store's position is not pulled.
///
/// # Errors
///
/// As [`sync_personal_state`].
async fn sync_with_store(
    library: &LibraryStore,
    source: &dyn ContentSource,
    scope: &SourceScope,
    account_id: &str,
    work_id: Option<&str>,
    opened: Option<&AtomicBool>,
) -> Result<PersonalSyncSummary> {
    let support = source.personal_state_support();
    if !support.any() {
        return Ok(PersonalSyncSummary {
            skipped: Some("store syncs no personal state"),
            ..PersonalSyncSummary::default()
        });
    }
    let plugin_key = source.plugin_key();
    // One run per account at a time: a scan's run and a queued run plan
    // from the same baselines, so they must not overlap.
    let lock = account_lock(plugin_key, account_id);
    let _held = lock.lock().await;
    let target = library
        .personal_sync_target(plugin_key, account_id)
        .await
        .map_err(library_error)?;
    let (user_id, sync_token) = match target {
        PersonalSyncTarget::Ready {
            user_id,
            sync_token,
        } => (user_id, sync_token),
        PersonalSyncTarget::Disabled => return Ok(skipped("sync is off for the account")),
        PersonalSyncTarget::NoPatron => return Ok(skipped("no patron is linked to the account")),
        PersonalSyncTarget::SharedAccount => {
            return Ok(skipped("more than one patron is linked to the account"))
        }
    };
    let mut run = PersonalSyncRun::default();
    let result = sync_account(
        library,
        source,
        scope,
        account_id,
        user_id,
        work_id,
        opened,
        sync_token.unwrap_or_default(),
        &mut run,
    )
    .await;
    match &result {
        // Switched off (or relinked) during the run: the run stopped, and
        // the account's row is not the run's to update.
        Ok(summary) if summary.skipped.is_some() => return result,
        Ok(summary) if summary.failed > 0 => {
            run.error = Some(format!(
                "the store did not save {} of {} changes; they are sent again on the next run",
                summary.failed, summary.pushed
            ));
        }
        Ok(_) => {}
        Err(err) => run.error = Some(err.to_string()),
    }
    library
        .finish_personal_sync(plugin_key, account_id, &run)
        .await
        .map_err(library_error)?;
    result
}

/// A store account, as `(plugin_key, account_id)`.
type AccountKey = (String, String);

/// The lock one account's sync runs take in turn.
type AccountLock = Arc<tokio::sync::Mutex<()>>;

/// The lock that keeps one account's sync runs from overlapping, shared by
/// every caller in this process (the scan and the daemon's job).
fn account_lock(plugin_key: &str, account_id: &str) -> AccountLock {
    /// One lock per `(plugin_key, account_id)` with a run in progress.
    static LOCKS: LazyLock<Mutex<HashMap<AccountKey, AccountLock>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut locks = LOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    // Drop the locks no run holds or waits on, so the map stays as small
    // as the set of accounts syncing now.
    locks.retain(|_, lock| Arc::strong_count(lock) > 1);
    Arc::clone(
        locks
            .entry((plugin_key.to_owned(), account_id.to_owned()))
            .or_default(),
    )
}

/// The reason a run stops when the account's sync was switched off, or
/// its patron changed, while it ran.
const SWITCHED_OFF: &str = "sync was switched off during the run";

/// Whether the run for `user_id` may still write: the account's sync is
/// still on and still for the same patron.
async fn still_on(
    library: &LibraryStore,
    plugin_key: &str,
    account_id: &str,
    user_id: i64,
) -> Result<bool> {
    library
        .personal_sync_still_for(plugin_key, account_id, user_id)
        .await
        .map_err(library_error)
}

/// A summary for a run that did not start.
fn skipped(why: &'static str) -> PersonalSyncSummary {
    PersonalSyncSummary {
        skipped: Some(why),
        ..PersonalSyncSummary::default()
    }
}

/// Wraps a library error as a storefront one.
fn library_error(err: bookclerk_library::LibraryError) -> SourceError {
    SourceError::Library(Box::new(err))
}

/// The run itself; `run` collects what to record on the sync row, and a
/// set `opened` stops the store's position from being pulled.
#[allow(clippy::too_many_arguments)] // One run's inputs, passed once.
async fn sync_account(
    library: &LibraryStore,
    source: &dyn ContentSource,
    scope: &SourceScope,
    account_id: &str,
    user_id: i64,
    work_id: Option<&str>,
    opened: Option<&AtomicBool>,
    sync_token: String,
    run: &mut PersonalSyncRun,
) -> Result<PersonalSyncSummary> {
    let support = source.personal_state_support();
    let plugin_key = source.plugin_key();
    // A store matched by product ids syncs the titles the account holds; a
    // store matched by identifiers (a reading tracker) syncs every work
    // the patron has state for or holds, by the work's identifiers.
    let by_identifiers = support.matching == PersonalMatch::Identifiers;
    let titles = if by_identifiers {
        library
            .personal_sync_patron_titles(plugin_key, account_id, user_id, work_id)
            .await
    } else {
        library
            .personal_sync_titles(plugin_key, account_id, user_id, work_id)
            .await
    }
    .map_err(library_error)?;
    let mut summary = PersonalSyncSummary {
        titles: titles.len(),
        ..PersonalSyncSummary::default()
    };
    let remote = read_remote(
        source, scope, account_id, &titles, sync_token, &support, run,
    )
    .await?;
    run.pulled = true;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0);
    let terms = StoreTerms {
        reads: support.reads.clone(),
        writes: support.writes.clone(),
        scale: support.rating_scale,
    };
    let owners = if by_identifiers {
        // A sync of one work sees only that work's baseline: a reference
        // the store reported for it that another title of the account
        // already holds stays with that title.
        let held_elsewhere = match work_id {
            Some(_) => {
                let new_refs: HashSet<String> = titles
                    .iter()
                    .filter_map(|t| {
                        let reported = remote.get(&t.product_id)?.store_ref.clone()?;
                        let own = t.baseline.as_ref().and_then(|b| b.store_ref.as_deref());
                        (!reported.is_empty() && own != Some(reported.as_str())).then_some(reported)
                    })
                    .collect();
                library
                    .personal_store_ref_holders(plugin_key, account_id, &new_refs)
                    .await
                    .map_err(library_error)?
            }
            None => HashMap::new(),
        };
        let mut owners = store_ref_owners(&titles, &remote);
        owners.extend(held_elsewhere);
        owners
    } else {
        HashMap::new()
    };
    let owns = |title: &PersonalTitle, store_ref: Option<&str>| {
        store_ref
            .filter(|r| !r.is_empty())
            .is_none_or(|r| owners.get(r).is_none_or(|owner| *owner == title.product_id))
    };
    // One store entry answers one title: a title whose reference another
    // title holds reads nothing and forgets the reference, so it can
    // neither pull that entry's state nor write over it.
    let baselines: Vec<Option<PersonalBaseline>> = titles
        .iter()
        .map(|title| {
            title.baseline.clone().map(|mut b| {
                if !owns(title, b.store_ref.as_deref()) {
                    b.store_ref = None;
                }
                b
            })
        })
        .collect();
    let sides: Vec<TitleSides<'_>> = titles
        .iter()
        .zip(&baselines)
        .map(|(title, baseline)| TitleSides {
            product_id: &title.product_id,
            local: &title.local,
            remote: remote
                .get(&title.product_id)
                .filter(|e| owns(title, e.store_ref.as_deref())),
            baseline: baseline.as_ref(),
            terms: &terms,
        })
        .collect();
    let mut plans = plan_by_work(&titles, &sides, now_ms);
    for (_, plan) in &mut plans {
        // A store matched by identifiers can only write a title it has
        // matched: one it gave a reference for.
        if by_identifiers && plan.baseline.store_ref.is_none() {
            plan.push = None;
        }
    }
    if !still_on(library, plugin_key, account_id, user_id).await? {
        return Ok(skipped(SWITCHED_OFF));
    }
    let mut baselines: Vec<(String, PersonalBaseline)> = Vec::new();
    // What each work's first product pulled for the whole work, and what of
    // it was written.
    let mut work_pulls: HashMap<&str, (PersonalPull, PulledFields)> = HashMap::new();
    for (title, plan) in &mut plans {
        let mut written = PulledFields::default();
        if !plan.pull.is_empty() {
            // A session that opened without this run plays from its own
            // position: pulling the store's under it would be overwritten
            // by its next report. The local side was read after the
            // session opened whenever the flag is seen here; when it was
            // read before, the pull's change-time guard skips it instead.
            let mut pull = plan.pull.clone();
            if opened.is_some_and(|o| o.load(Ordering::SeqCst)) {
                pull.position = None;
            }
            written = library
                .apply_personal_pull(user_id, title, &pull)
                .await
                .map_err(library_error)?;
            if written.any() {
                summary.pulled += 1;
            }
        }
        let (work_pull, work_written) = work_pulls
            .entry(title.work_id.as_str())
            .or_insert_with(|| (plan.pull.clone(), written));
        let pulled = PersonalPull {
            position: plan.pull.position,
            ..work_pull.clone()
        };
        let written = PulledFields {
            position: written.position,
            ..*work_written
        };
        // A field the patron changed while the store was read keeps its old
        // baseline, so the next run merges it again.
        keep_unwritten(plan, title.baseline.as_ref(), &pulled, written);
        if title.baseline.as_ref() != Some(&plan.baseline) {
            baselines.push((title.product_id.clone(), plan.baseline.clone()));
        }
    }
    library
        .record_personal_baselines(plugin_key, account_id, &baselines)
        .await
        .map_err(library_error)?;

    let mut pushes: Vec<Push<'_>> = plans
        .iter()
        .filter_map(|(title, plan)| {
            Some(Push {
                title,
                held: plan.baseline.clone(),
                pushed: plan.pushed.clone(),
                off_shelf: plan.off_shelf,
                change: plan.push.clone()?,
                apart: false,
                refused: false,
                given_up: false,
            })
        })
        .collect();
    summary.pushed = pushes.len();
    for part in pushes.chunks_mut(MAX_PERSONAL_STATE_BATCH) {
        let sent = send_batch(
            library,
            source,
            scope,
            account_id,
            user_id,
            part,
            &mut summary,
        );
        if !sent.await? {
            return Ok(skipped(SWITCHED_OFF));
        }
    }
    // A run with failed writes has not pushed everything: the account
    // shows the failure, and its last push time stays where it was.
    run.pushed = summary.failed == 0;
    if work_id.is_none() && support.wanted_titles {
        let wished = wish_for_wanted(library, source, scope, account_id, user_id, &mut summary);
        if !wished.await? {
            return Ok(skipped(SWITCHED_OFF));
        }
    }
    Ok(summary)
}

/// Puts the titles on the store's want-to-read list that the library lacks
/// on the patron's wishlist.
///
/// Each entry is considered once while it stays on the list, so a wish the
/// patron removes does not come back. An entry that left the list is
/// forgotten once the whole list was read; its wish stays.
///
/// # Arguments
///
/// * `library`, `source`, `scope`, `account_id` - As
///   [`sync_personal_state`].
/// * `user_id` - The patron the run started for.
/// * `summary` - Counts the wishes made.
///
/// # Returns
///
/// `false` when the account's sync was switched off (or its patron
/// changed) before the list was read.
///
/// # Errors
///
/// Returns the store's error or the database error. Wishes made before it
/// stay.
async fn wish_for_wanted(
    library: &LibraryStore,
    source: &dyn ContentSource,
    scope: &SourceScope,
    account_id: &str,
    user_id: i64,
    summary: &mut PersonalSyncSummary,
) -> Result<bool> {
    let plugin_key = source.plugin_key();
    let mut seen = library
        .seen_wanted_titles(plugin_key, account_id)
        .await
        .map_err(library_error)?;
    let mut gone = seen.clone();
    let mut cursor = String::new();
    for _ in 0..MAX_WANTED_PAGES {
        let Some(page) = paced(|| source.list_wanted_titles(scope, account_id, &cursor)).await?
        else {
            return Ok(true);
        };
        if !still_on(library, plugin_key, account_id, user_id).await? {
            return Ok(false);
        }
        for title in &page.titles {
            gone.remove(&title.store_ref);
            if seen.contains(&title.store_ref) {
                continue;
            }
            match library.wish_for_wanted_title(user_id, title).await {
                Ok(WantedTitleOutcome::Wished) => summary.wished += 1,
                Ok(WantedTitleOutcome::Held | WantedTitleOutcome::AlreadyWished) => {}
                // Not recorded: the patron may get an identity later.
                Ok(WantedTitleOutcome::NoIdentity) => return Ok(true),
                // A title no listing can carry never will be one.
                Err(bookclerk_library::LibraryError::Invalid(reason)) => {
                    tracing::debug!(source = %source.id(), reason, "a wanted title names no work");
                }
                Err(err) => return Err(library_error(err)),
            }
            library
                .record_wanted_title(plugin_key, account_id, &title.store_ref)
                .await
                .map_err(library_error)?;
            seen.insert(title.store_ref.clone());
        }
        if page.next_cursor.is_empty() {
            let gone: Vec<String> = gone.into_iter().collect();
            library
                .forget_wanted_titles(plugin_key, account_id, &gone)
                .await
                .map_err(library_error)?;
            return Ok(true);
        }
        cursor = page.next_cursor;
    }
    tracing::warn!(
        source = %source.id(),
        pages = MAX_WANTED_PAGES,
        "the store's want-to-read list is longer than one sync reads; the rest is left out"
    );
    Ok(true)
}

/// True when `change` still carries a field to save.
fn has_fields(change: &PersonalStateChange) -> bool {
    any_personal_field(&change.fields)
}

/// Merges the titles of one account, the products of one work together, in
/// the titles' order.
///
/// # Arguments
///
/// * `titles` - The titles.
/// * `sides` - What to merge for each title, in the same order.
/// * `now_ms` - The host's time, unix milliseconds.
fn plan_by_work<'a>(
    titles: &'a [PersonalTitle],
    sides: &[TitleSides<'_>],
    now_ms: u64,
) -> Vec<(&'a PersonalTitle, TitlePlan)> {
    let mut by_work: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, title) in titles.iter().enumerate() {
        by_work.entry(&title.work_id).or_default().push(index);
    }
    let mut planned: Vec<(usize, TitlePlan)> = Vec::with_capacity(titles.len());
    for indexes in by_work.into_values() {
        let group: Vec<TitleSides<'_>> = indexes
            .iter()
            .filter_map(|index| sides.get(*index).copied())
            .collect();
        planned.extend(indexes.into_iter().zip(plan_work_titles(&group, now_ms)));
    }
    planned.sort_by_key(|(index, _)| *index);
    titles
        .iter()
        .zip(planned.into_iter().map(|(_, plan)| plan))
        .collect()
}

/// One title's change on its way to the store.
struct Push<'a> {
    /// The title.
    title: &'a PersonalTitle,
    /// The title's baseline now, moved on by each outcome.
    held: PersonalBaseline,
    /// Its baseline once the store applied the whole change.
    pushed: PersonalBaseline,
    /// The title was on no shelf at the store when it was read.
    off_shelf: bool,
    /// What is still to be sent; one with no fields left is done.
    change: PersonalStateChange,
    /// The store refused the fields together, so they go one at a time.
    apart: bool,
    /// The store refused a field.
    refused: bool,
    /// The store did not save the change; the next run sends it again.
    given_up: bool,
}

impl Push<'_> {
    /// The change to send next, `None` when nothing is left for this run:
    /// everything left, or its first field once they go [`Self::apart`].
    fn next(&self) -> Option<PersonalStateChange> {
        if self.given_up || !has_fields(&self.change) {
            return None;
        }
        let mut next = self.change.clone();
        if self.apart {
            next.fields = first_field(&next.fields);
        }
        Some(next)
    }

    /// Settles `sent`, which the store applied (`applied`) or refused.
    ///
    /// The store answers one outcome for the whole change, so a refusal of
    /// several fields does not say which it kept: they are sent again one
    /// at a time (saving a value twice is harmless), and each settles on
    /// its own.
    ///
    /// # Returns
    ///
    /// True when the baseline moved on.
    fn settle(&mut self, sent: &PersonalFields, applied: bool) -> bool {
        if applied {
            self.held.accept(&self.pushed, sent);
        } else if *sent == first_field(sent) {
            self.refused = true;
            self.held.refuse(&self.pushed, sent, self.off_shelf);
        } else {
            self.apart = true;
            return false;
        }
        let left = &mut self.change.fields;
        left.position &= !sent.position;
        left.finished &= !sent.finished;
        left.ratings &= !sent.ratings;
        left.review &= !sent.review;
        left.reading_status &= !sent.reading_status;
        left.reading_dates &= !sent.reading_dates;
        true
    }
}

/// The first field of `fields` on its own. The finished mark and the shelf
/// come before the ratings, dates and review, which a store may take only
/// for a shelved title.
fn first_field(fields: &PersonalFields) -> PersonalFields {
    let mut first = PersonalFields::default();
    if fields.position {
        first.position = true;
    } else if fields.finished {
        first.finished = true;
    } else if fields.reading_status {
        first.reading_status = true;
    } else if fields.reading_dates {
        first.reading_dates = true;
    } else if fields.ratings {
        first.ratings = true;
    } else {
        first.review = fields.review;
    }
    first
}

/// Sends one batch of changes and records each one's outcome.
///
/// A change of several fields the store refuses is sent again a field at a
/// time ([`Push::settle`]), so one field it won't take keeps no other from
/// it.
///
/// A store that stops part-way keeps the outcomes it gave. When it asked
/// to slow down, the changes it did not save are sent again after the wait
/// it named; a run of [`MAX_PACED_RETRIES`] waits without one more change
/// settled ends the sync.
///
/// # Arguments
///
/// * `library`, `source`, `scope`, `account_id` - As
///   [`sync_personal_state`].
/// * `user_id` - The patron the run started for.
/// * `part` - The changes, at most [`MAX_PERSONAL_STATE_BATCH`].
/// * `summary` - Counts the outcomes.
///
/// # Returns
///
/// `false` when the account's sync was switched off (or its patron
/// changed) before everything was sent.
///
/// # Errors
///
/// Returns the store's error, the reason it stopped part-way, or the
/// database error.
async fn send_batch(
    library: &LibraryStore,
    source: &dyn ContentSource,
    scope: &SourceScope,
    account_id: &str,
    user_id: i64,
    part: &mut [Push<'_>],
    summary: &mut PersonalSyncSummary,
) -> Result<bool> {
    let plugin_key = source.plugin_key();
    let mut waits = 0;
    loop {
        if !still_on(library, plugin_key, account_id, user_id).await? {
            return Ok(false);
        }
        recheck_review_consent(library, user_id, part).await?;
        let (mut left, changes): (Vec<&mut Push<'_>>, Vec<PersonalStateChange>) = part
            .iter_mut()
            .filter_map(|push| push.next().map(|change| (push, change)))
            .unzip();
        if left.is_empty() {
            break;
        }
        let reply = paced(|| source.write_personal_state(scope, account_id, &changes)).await?;
        let by_product: HashMap<&str, &PersonalWriteOutcome> = reply
            .outcomes
            .iter()
            .map(|outcome| (outcome.product_id.as_str(), outcome))
            .collect();
        let mut settled: Vec<(String, PersonalBaseline)> = Vec::new();
        let mut unsaved: Vec<&mut Push<'_>> = Vec::new();
        let answers = left.len();
        for (push, change) in left.drain(..).zip(&changes) {
            let product_id = change.entry.product_id.as_str();
            let outcome = by_product.get(product_id);
            let applied = match outcome.map_or(PersonalWriteStatus::Unknown, |o| o.status) {
                PersonalWriteStatus::Applied => true,
                PersonalWriteStatus::Refused => {
                    tracing::info!(
                        source = %source.id(),
                        product_id,
                        code = outcome.and_then(|o| o.code.as_deref()).unwrap_or(""),
                        reason = outcome.and_then(|o| o.message.as_deref()).unwrap_or(""),
                        "the store refused a personal-state change; the patron's value stays"
                    );
                    false
                }
                PersonalWriteStatus::Failed | PersonalWriteStatus::Unknown => {
                    unsaved.push(push);
                    continue;
                }
            };
            if push.settle(&change.fields, applied) {
                settled.push((product_id.to_owned(), push.held.clone()));
            }
            if !has_fields(&push.change) {
                if push.refused {
                    summary.refused += 1;
                } else {
                    summary.applied += 1;
                }
            }
        }
        // Each reply's outcomes are recorded before anything more is sent,
        // so a later failure does not resend them.
        library
            .record_personal_baselines(plugin_key, account_id, &settled)
            .await
            .map_err(library_error)?;
        if unsaved.is_empty() {
            // After a stop too: a next call, for fields sent apart, finds
            // out for itself whether the store is still stopped.
            continue;
        }
        if unsaved.len() < answers {
            waits = 0;
        }
        match reply.stop {
            Some(SourceError::RateLimited(wait)) if waits < MAX_PACED_RETRIES => {
                waits += 1;
                wait_out(wait, waits).await;
            }
            stop => {
                summary.failed += unsaved.len();
                if let Some(stop) = stop {
                    return Err(stop);
                }
                for push in unsaved {
                    push.given_up = true;
                }
            }
        }
    }
    Ok(true)
}

/// Takes the review out of each change in `part` whose patron no longer
/// lets it post, or edited it since the run read it; the review's old
/// baseline stays, so the next run merges it again. The other fields of
/// the change are still sent.
async fn recheck_review_consent(
    library: &LibraryStore,
    user_id: i64,
    part: &mut [Push<'_>],
) -> Result<()> {
    let works: Vec<String> = part
        .iter()
        .filter(|push| push.change.fields.review)
        .map(|push| push.title.work_id.clone())
        .collect();
    if works.is_empty() {
        return Ok(());
    }
    let posting = library
        .reviews_posting(user_id, &works)
        .await
        .map_err(library_error)?;
    for push in part.iter_mut() {
        if !push.change.fields.review {
            continue;
        }
        let entry = &push.change.entry;
        let same = posting.get(&push.title.work_id).is_some_and(|now| {
            now.title == entry.review_title && Some(&now.text) == entry.review_text.as_ref()
        });
        if same {
            continue;
        }
        push.change.fields.review = false;
        push.change.entry.review_title = None;
        push.change.entry.review_text = None;
        push.change.entry.review_changed_at_unix_ms = None;
    }
    Ok(())
}

/// Puts back the old baseline of each field in `pulled` that was not
/// written, in both the post-pull and the post-push baselines, and takes
/// it out of the push.
///
/// `pulled` is what the title's work pulled: the push of a work's other
/// product was planned as if it had been written.
fn keep_unwritten(
    plan: &mut TitlePlan,
    old: Option<&PersonalBaseline>,
    pulled: &PersonalPull,
    written: PulledFields,
) {
    let old = old.cloned().unwrap_or_default();
    /// Restores one field and its standing refusal.
    macro_rules! keep {
        ($field:ident, $push:ident) => {
            for kept in [&mut plan.baseline, &mut plan.pushed] {
                kept.$field.clone_from(&old.$field);
                kept.refused.$field.clone_from(&old.refused.$field);
                kept.refused.off_shelf |= old.refused.off_shelf;
                kept.refused.settle_off_shelf();
            }
            if let Some(push) = plan.push.as_mut() {
                push.fields.$push = false;
            }
        };
    }
    if pulled.position.is_some() && !written.position {
        keep!(position, position);
    }
    // The finished flag and the shelf move together.
    if (pulled.finished.is_some() && !written.finished)
        || (pulled.status.is_some() && !written.status)
    {
        keep!(finished, finished);
        keep!(status, reading_status);
    }
    if pulled.ratings.is_some() && !written.ratings {
        keep!(ratings, ratings);
    }
    if pulled.review.is_some() && !written.review {
        keep!(review, review);
    }
    if pulled.dates.is_some() && !written.dates {
        keep!(dates, reading_dates);
    }
    if plan.push.as_ref().is_some_and(|push| !has_fields(push)) {
        plan.push = None;
    }
}

/// Most times one personal-state call is retried after the store asked to
/// slow down, before the run gives up and the next sync starts over.
const MAX_PACED_RETRIES: u32 = 4;

/// The wait after a "slow down" that named no time.
const DEFAULT_PACE: Duration = Duration::from_secs(30);

/// The longest wait taken on one "slow down", whatever the store asked.
const MAX_PACE: Duration = Duration::from_secs(120);

/// Runs one personal-state call, waiting out a store's "slow down"
/// ([`SourceError::RateLimited`]) and trying again, so a store with a
/// per-minute limit (Hardcover's is 60 a minute) is paced through a long
/// sync instead of failing it part way.
///
/// # Arguments
///
/// * `call` - Makes the call; run again after each wait.
///
/// # Errors
///
/// Returns the call's error, or the last "slow down" once
/// [`MAX_PACED_RETRIES`] waits have not been enough.
async fn paced<T, F, Fut>(mut call: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let mut retries = 0;
    loop {
        match call().await {
            Err(SourceError::RateLimited(wait)) if retries < MAX_PACED_RETRIES => {
                retries += 1;
                wait_out(wait, retries).await;
            }
            other => return other,
        }
    }
}

/// Waits as long as a "slow down" asked, or [`DEFAULT_PACE`] when it named
/// no time, at most [`MAX_PACE`]. `retries` counts the waits so far, for
/// the log.
async fn wait_out(asked: Option<Duration>, retries: u32) {
    let wait = asked.unwrap_or(DEFAULT_PACE).min(MAX_PACE);
    tracing::debug!(
        wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
        retries,
        "personal-state sync waits for the store's rate limit"
    );
    tokio::time::sleep(wait).await;
}

/// Which title holds each store reference, for a store matched by
/// identifiers, across the whole sync rather than one read batch.
///
/// A title keeps the reference its baseline already holds; a reference
/// nobody held goes to the first title, in sync order, the store reported
/// it for. Every other title the store matched to the same entry loses it.
///
/// # Arguments
///
/// * `titles` - The titles of this sync, in order.
/// * `remote` - The store's entries for them, by product id.
///
/// # Returns
///
/// The owning title's product id for each store reference.
fn store_ref_owners(
    titles: &[PersonalTitle],
    remote: &HashMap<String, PersonalStateEntry>,
) -> HashMap<String, String> {
    let mut owners: HashMap<String, String> = HashMap::new();
    let known = titles.iter().filter_map(|t| {
        let store_ref = t.baseline.as_ref()?.store_ref.as_deref()?;
        Some((store_ref, t))
    });
    let reported = titles.iter().filter_map(|t| {
        let store_ref = remote.get(&t.product_id)?.store_ref.as_deref()?;
        Some((store_ref, t))
    });
    for (store_ref, title) in known.chain(reported) {
        if !store_ref.is_empty() {
            owners
                .entry(store_ref.to_owned())
                .or_insert_with(|| title.product_id.clone());
        }
    }
    owners
}

/// The store's entries for `titles`, read in batches.
///
/// `support` gives the fields to read and how the store names titles: by
/// product id, or by the titles' identifiers and store references.
async fn read_remote(
    source: &dyn ContentSource,
    scope: &SourceScope,
    account_id: &str,
    titles: &[PersonalTitle],
    sync_token: String,
    support: &PersonalStateSupport,
    run: &mut PersonalSyncRun,
) -> Result<HashMap<String, PersonalStateEntry>> {
    let fields = support.reads.clone();
    let by_identifiers = support.matching == PersonalMatch::Identifiers;
    let mut remote = HashMap::new();
    if !any_personal_field(&fields) {
        return Ok(remote);
    }
    // The store's new token is kept only once every page has been read: a
    // failed read must start from the old token next time.
    let mut token = None;
    for part in titles.chunks(MAX_PERSONAL_STATE_BATCH) {
        let mut query = PersonalStateQuery {
            product_ids: part.iter().map(|t| t.product_id.clone()).collect(),
            sync_token: sync_token.clone(),
            cursor: String::new(),
            fields: fields.clone(),
            titles: if by_identifiers {
                part.iter()
                    .map(|t| PersonalTitleRef {
                        product_id: t.product_id.clone(),
                        identifiers: t.identifiers.clone(),
                        store_ref: t
                            .baseline
                            .as_ref()
                            .and_then(|b| b.store_ref.clone())
                            .unwrap_or_default(),
                    })
                    .collect()
            } else {
                Vec::new()
            },
        };
        let mut pages = 0;
        loop {
            if pages == MAX_READ_PAGES {
                // Merging part of the store's state could send an older
                // Bookclerk value over a newer one on an unread page.
                return Err(SourceError::Api(format!(
                    "the store's personal-state read did not end within {MAX_READ_PAGES} pages"
                )));
            }
            pages += 1;
            let Some(page) =
                paced(|| source.read_personal_state(scope, account_id, &query)).await?
            else {
                if token.is_some() {
                    run.sync_token = token;
                }
                return Ok(remote);
            };
            if !page.sync_token.is_empty() {
                token = Some(page.sync_token.clone());
            }
            for entry in page.entries {
                remote.insert(entry.product_id.clone(), entry);
            }
            if page.next_cursor.is_empty() {
                break;
            }
            query.cursor = page.next_cursor;
        }
    }
    if token.is_some() {
        run.sync_token = token;
    }
    Ok(remote)
}

#[cfg(test)]
#[path = "personal_sync_tests.rs"]
mod tests;
