//! The drop folder runner (`docs/server/drop-folders.md`).
//!
//! Every deployed storage instance with the intake role is a drop folder.
//! This node lists each one it runs, groups the listing into items
//! (`bookclerk_intake::ItemGrouper`), and stores how far each item has come
//! (`control_plane::intake_items`). An item whose files have not changed for
//! the folder's quiet period is handed to the ingest job as one batch whose
//! members are storage references into the folder; the job copies them
//! from there. When the batch ends, the item is moved to `_imported/`,
//! deleted, or left, as the folder's settings say.
//!
//! The batch id is chosen and stored on the item before the batch is
//! created, so a restart at any point finds the batch or knows it was never
//! written; an item is never handed to two batches.
//!
//! Watching is the storage plugin's own change feed; it only starts a pass
//! sooner. A full listing every `scan_interval_seconds` is the baseline, so
//! a folder whose plugin sleeps, or a share that delivers no events, still
//! works. Claiming work is the ingest job's; nothing here acts on an event.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bookclerk_config::{
    AfterIngest, IntakeAttribution, IntakeSettings, FAILED_FOLDER, IMPORTED_FOLDER,
};
use bookclerk_control_plane::{
    apply_intake_writes, batch_members, cancel_batch, finish_intake_item, intake_settings_cached,
    load_batch, load_intake_items, CleanupAction, CleanupOutcome, CleanupPlan, IngestBatchId,
    IngestMember, IngestState, IntakeFinish, IntakeItemRecord, IntakeRef, IntakeWrite,
    MemberOutcome, MemberSpec,
};
use bookclerk_intake::{
    signature_of, step, ItemGrouper, ItemMember, ListedObject, ObservedItem, Step,
};
use bookclerk_library::LibraryStore;
use bookclerk_plugin_host::DeployedIntake;
use bookclerk_storage::intent::enforces_delete_if_match;
use bookclerk_storage::{
    ListRequest, MoveOptions, StorageBackend, StorageError, WriteCondition, MAX_LIST_PAGE,
};
use tracing::{debug, info, warn};

use crate::api::AppState;

/// How often the runner wakes to see whether a folder is due.
const TICK: Duration = Duration::from_secs(15);

/// Most change-feed entries read per wake; more only means another pass.
const FEED_PAGE: u32 = 256;

/// Most names tried for one failure note before it is left unwritten.
const NOTE_NAMES: u32 = 10;

/// Who holds the books of one drop folder item.
#[derive(Debug, Clone, PartialEq, Eq)]
#[doc(hidden)]
pub enum IntakeHolder {
    /// This patron, by user id.
    Patron(i64),
}

/// One file of a settled item, as the ingest job is given it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[doc(hidden)]
pub struct SubmittedMember {
    /// Its path inside the book: the item's own folder and file names,
    /// without a patron folder (`Dune/01.mp3`, or `Dune.m4b`).
    pub path: String,
    /// Its storage key exactly as the folder plugin lists it (prefix
    /// included), which the job reads.
    pub key: String,
    /// Size in bytes when it settled.
    pub size: u64,
    /// The backend's change signature when it settled, possibly empty.
    pub signature: String,
}

/// One settled item handed to the ingest job.
#[derive(Debug, Clone, PartialEq, Eq)]
#[doc(hidden)]
pub struct IntakeSubmission {
    /// The batch id to create the batch under; already stored on the
    /// item's record.
    pub batch_id: IngestBatchId,
    /// The drop folder's plugin instance id; members are read through it.
    pub plugin_instance_id: String,
    /// The item's key relative to the folder.
    pub item_key: String,
    /// The item's files.
    pub members: Vec<SubmittedMember>,
    /// The signature that settled, as hex; the job compares it before it
    /// reads and fails the item if the files moved.
    pub signature: String,
    /// Who holds the books.
    pub holder: IntakeHolder,
}

/// Why an item was not handed to the ingest job.
#[derive(Debug)]
#[doc(hidden)]
pub enum HandOffError {
    /// The item can never be ingested as it is (a path or reference the
    /// job refuses, a holder who is not active); it goes to `_failed/`.
    Refused(String),
    /// The job could not be queued now (queue full, database error). The
    /// batch may be left open; the next finishing pass cancels it and the
    /// item settles again.
    Unavailable(anyhow::Error),
}

/// The ingest job's side of the hand-off.
#[async_trait]
#[doc(hidden)]
pub trait IngestHandOff: Send + Sync {
    /// Creates and queues the ingest batch `submission.batch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`HandOffError`] when the batch was refused or not queued.
    async fn submit(&self, submission: IntakeSubmission) -> Result<(), HandOffError>;
}

/// The daemon's hand-off: one `ingest_batch` job per item, through
/// [`crate::uploads::queue_intake_batch`].
#[doc(hidden)]
pub struct QueueHandOff<'a> {
    /// The daemon state the job is queued through.
    pub state: &'a AppState,
}

#[async_trait]
impl IngestHandOff for QueueHandOff<'_> {
    async fn submit(&self, submission: IntakeSubmission) -> Result<(), HandOffError> {
        let IntakeHolder::Patron(user_id) = submission.holder;
        let mut specs = Vec::with_capacity(submission.members.len());
        for member in submission.members {
            let path = bookclerk_archive::EntryPath::admit(&member.path).map_err(|err| {
                HandOffError::Refused(format!("{} is not a usable file name: {err}", member.path))
            })?;
            specs.push(MemberSpec {
                path,
                size: member.size,
                sha256: None,
                intake: Some(IntakeRef {
                    key: member.key,
                    signature: Some(member.signature).filter(|s| !s.is_empty()),
                }),
            });
        }
        match crate::uploads::queue_intake_batch(
            self.state,
            &submission.batch_id,
            user_id,
            &submission.plugin_instance_id,
            &specs,
        )
        .await
        {
            Ok(()) => Ok(()),
            Err(crate::uploads::IntakeError::Refused(refusal)) => {
                Err(HandOffError::Refused(refusal.to_string()))
            }
            Err(crate::uploads::IntakeError::Queue(refusal)) => {
                Err(HandOffError::Unavailable(anyhow::anyhow!("{refusal:?}")))
            }
        }
    }
}

/// What one pass over a drop folder did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[doc(hidden)]
pub struct PassReport {
    /// Items the listing showed.
    pub items: usize,
    /// Items handed to the ingest job.
    pub queued: Vec<String>,
    /// Items whose patron folder names nobody; they wait for an
    /// Administrator.
    pub unassigned: Vec<String>,
    /// Items the ingest job refused outright; they went to `_failed/`.
    pub refused: Vec<String>,
    /// The time, unix milliseconds, against which the pass judged which
    /// items had settled.
    pub evaluated_ms: u64,
}

/// One drop folder as the runner works on it.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct Folder<'a> {
    /// The library database.
    pub store: &'a LibraryStore,
    /// The drop folder's plugin instance id.
    pub instance_id: &'a str,
    /// Storage over the folder's guest.
    pub backend: &'a dyn StorageBackend,
    /// The folder plugin's key prefix.
    pub prefix: &'a str,
    /// The folder's settings.
    pub settings: &'a IntakeSettings,
}

/// A whole listing of a drop folder.
#[derive(Debug, Default)]
struct Listing {
    /// The listing grouped into items.
    items: Vec<ObservedItem>,
    /// Each listed object's ETag, by key relative to the prefix, where the
    /// backend gave one; a move names it so it touches only that version.
    etags: BTreeMap<String, String>,
}

impl Listing {
    /// The listed item with `key`.
    fn item(&self, key: &str) -> Option<&ObservedItem> {
        self.items
            .binary_search_by(|item| item.key.as_str().cmp(key))
            .ok()
            .and_then(|index| self.items.get(index))
    }
}

/// The change signature the grouper compares for one listed object: the
/// backend's signature, else its ETag, else its modification time, else
/// nothing (then only the size can show a change).
fn object_signature(info: &bookclerk_storage::ObjectInfo) -> String {
    if let Some(signature) = info.signature.as_deref().filter(|s| !s.is_empty()) {
        return signature.to_string();
    }
    if let Some(etag) = info.etag.as_deref().filter(|s| !s.is_empty()) {
        return format!("etag:{etag}");
    }
    info.modified_at_ms
        .map(|ms| format!("mtime:{ms}"))
        .unwrap_or_default()
}

/// The cursor for the next page, or `None` at the end.
///
/// # Errors
///
/// Fails a listing whose backend hands back a cursor it gave before: it
/// would never end, and only complete listings are acted on.
fn next_cursor(
    seen: &mut BTreeSet<String>,
    next: Option<String>,
) -> anyhow::Result<Option<String>> {
    match next {
        None => Ok(None),
        Some(cursor) if seen.insert(cursor.clone()) => Ok(Some(cursor)),
        Some(_) => anyhow::bail!("the folder listing repeated a page cursor"),
    }
}

/// Lists the whole folder under `prefix` and groups it into items, with
/// member keys relative to the prefix.
///
/// # Errors
///
/// Returns the listing error, or an error for a listing that repeats a
/// cursor.
async fn observe(
    backend: &dyn StorageBackend,
    prefix: &str,
    settings: &IntakeSettings,
) -> anyhow::Result<Listing> {
    let mut grouper = ItemGrouper::new(settings);
    let mut etags = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = backend
            .list_hinted(&ListRequest {
                prefix: prefix.to_string(),
                cursor: cursor.clone(),
                limit: MAX_LIST_PAGE,
                with_signatures: true,
                modified_since_ms: None,
            })
            .await?;
        for info in &page.page.objects {
            let Some(relative) = info.key.strip_prefix(prefix) else {
                continue;
            };
            let signature = object_signature(info);
            grouper.add(ListedObject {
                key: relative,
                size: info.size,
                signature: &signature,
            });
            if let Some(etag) = info.etag.as_deref().filter(|etag| !etag.is_empty()) {
                etags.insert(relative.to_string(), etag.to_string());
            }
        }
        cursor = next_cursor(&mut seen, page.page.next_cursor)?;
        if cursor.is_none() {
            break;
        }
    }
    Ok(Listing {
        items: grouper.finish(),
        etags,
    })
}

/// Who holds `item`'s books under `settings`, or `None` when its patron
/// folder names nobody.
async fn holder_of(
    store: &LibraryStore,
    settings: &IntakeSettings,
    item: &ObservedItem,
) -> anyhow::Result<Option<IntakeHolder>> {
    match settings.attribute_to {
        IntakeAttribution::Owner => Ok(settings.patron.map(IntakeHolder::Patron)),
        IntakeAttribution::Subfolder => {
            let Some(folder) = item.patron_folder.as_deref() else {
                return Ok(None);
            };
            Ok(store
                .get_user_by_login_name(folder)
                .await?
                .map(|user| IntakeHolder::Patron(user.id)))
        }
    }
}

/// The submission for a settled `item` of `folder`.
fn submission_of(
    folder: Folder<'_>,
    item: &ObservedItem,
    batch_id: IngestBatchId,
    holder: IntakeHolder,
) -> IntakeSubmission {
    let patron_folder = item
        .patron_folder
        .as_deref()
        .map(|patron| format!("{patron}/"));
    let members = item
        .members
        .iter()
        .map(|member| SubmittedMember {
            path: patron_folder
                .as_deref()
                .and_then(|patron| member.key.strip_prefix(patron))
                .unwrap_or(&member.key)
                .to_string(),
            key: format!("{}{}", folder.prefix, member.key),
            size: member.size,
            signature: member.signature.clone(),
        })
        .collect();
    IntakeSubmission {
        batch_id,
        plugin_instance_id: folder.instance_id.to_string(),
        item_key: item.key.clone(),
        members,
        signature: item.signature.to_hex(),
        holder,
    }
}

/// One pass over a drop folder: list, compare with the stored records,
/// store the changes, and hand settled items to `handoff`.
///
/// # Arguments
///
/// * `folder` - The drop folder.
/// * `now` - The clock, unix milliseconds; read once the listing is
///   complete, so a quiet period never starts before the listing saw the
///   files.
/// * `handoff` - The ingest job's side; `None` keeps settled items waiting.
///
/// # Errors
///
/// Returns a listing or database error; nothing is half-stored, since each
/// record write is idempotent and the next pass reconciles.
#[doc(hidden)]
pub async fn run_pass(
    folder: Folder<'_>,
    now: &(dyn Fn() -> u64 + Sync),
    handoff: Option<&dyn IngestHandOff>,
) -> anyhow::Result<PassReport> {
    let listing = observe(folder.backend, folder.prefix, folder.settings).await?;
    let now_ms = now();
    let mut records = load_intake_items(folder.store, folder.instance_id).await?;
    let settle_ms = u64::from(folder.settings.settle_seconds) * 1_000;
    let mut report = PassReport {
        items: listing.items.len(),
        evaluated_ms: now_ms,
        ..PassReport::default()
    };
    let mut writes = Vec::new();
    let mut ready = Vec::new();
    for item in &listing.items {
        let record = records.remove(&item.key);
        if record
            .as_ref()
            .and_then(|record| record.alternate_signature)
            == Some(item.signature)
        {
            continue;
        }
        let tracked = record.map(|record| record.tracked);
        match step(tracked.as_ref(), Some(item), now_ms, settle_ms) {
            Step::Keep | Step::Forget => {}
            Step::Store(record) => writes.push(IntakeWrite::Store {
                item_key: item.key.clone(),
                tracked: record,
            }),
            Step::Ready(_) => ready.push(item),
        }
    }
    for (item_key, record) in records {
        if step(Some(&record.tracked), None, now_ms, settle_ms) == Step::Forget {
            writes.push(IntakeWrite::Forget { item_key });
        }
    }
    apply_intake_writes(folder.store, folder.instance_id, &writes).await?;

    let Some(handoff) = handoff else {
        return Ok(report);
    };
    // Each item's batch id is stored before its batch is created.
    let mut handing = Vec::new();
    for item in ready {
        match holder_of(folder.store, folder.settings, item).await? {
            Some(holder) => handing.push((item, holder, IngestBatchId::new())),
            None => report.unassigned.push(item.key.clone()),
        }
    }
    let queued: Vec<IntakeWrite> = handing
        .iter()
        .map(|(item, _, batch_id)| IntakeWrite::Queue {
            item_key: item.key.clone(),
            signature: item.signature,
            batch_id: batch_id.as_str().to_string(),
        })
        .collect();
    apply_intake_writes(folder.store, folder.instance_id, &queued).await?;
    let day = day_of(now_ms);
    for (item, holder, batch_id) in handing {
        let submission = submission_of(folder, item, batch_id.clone(), holder);
        match handoff.submit(submission).await {
            Ok(()) => report.queued.push(item.key.clone()),
            Err(HandOffError::Refused(reason)) => {
                warn!(
                    plugin_instance_id = folder.instance_id,
                    item = %item.key,
                    reason = %reason,
                    "drop folder item refused by the ingest job"
                );
                let finished = finish_one(
                    folder,
                    &listing,
                    &item.key,
                    batch_id.as_str(),
                    item.signature,
                    &IngestOutcome::Failed(reason),
                    &day,
                    now_ms,
                )
                .await;
                match finished {
                    Ok(()) => report.refused.push(item.key.clone()),
                    // The record still names a batch that was never
                    // written; the next finishing pass lets it settle
                    // again.
                    Err(err) => warn!(
                        plugin_instance_id = folder.instance_id,
                        item = %item.key,
                        error = %err,
                        "a refused drop folder item could not be finished"
                    ),
                }
            }
            Err(HandOffError::Unavailable(err)) => warn!(
                plugin_instance_id = folder.instance_id,
                item = %item.key,
                error = %err,
                "drop folder item could not be queued for ingest; it settles again"
            ),
        }
    }
    Ok(report)
}

/// The `_imported/` day folder name for the unix-millisecond time `ms`.
fn day_of(ms: u64) -> String {
    let date = i64::try_from(ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .unwrap_or_default()
        .date_naive();
    day_folder(date)
}

/// How a finished ingest batch went for its drop folder item, from the
/// batch's final state and its members' outcomes.
///
/// The item counts as added when the batch finished and at least one file
/// was stored (matched, needing review, or already present) with none
/// failing to store. Files the job refused on their own (an extra it does
/// not keep) do not fail the item.
///
/// # Returns
///
/// `None` while the batch has not finished.
fn outcome_of(state: IngestState, members: &[IngestMember]) -> Option<IngestOutcome> {
    if !state.is_final() {
        return None;
    }
    let mut stored = false;
    let mut problems = Vec::new();
    for member in members {
        match member.outcome {
            MemberOutcome::Matched | MemberOutcome::NeedsReview | MemberOutcome::Duplicate => {
                stored = true;
            }
            MemberOutcome::Expanded | MemberOutcome::Refused => {}
            MemberOutcome::Failed | MemberOutcome::Pending => problems.push(format!(
                "{}: {}",
                member.path,
                member.reason.as_deref().unwrap_or("not stored")
            )),
        }
    }
    let ended = match state {
        IngestState::Done => None,
        IngestState::Failed => Some("the ingest job gave up"),
        IngestState::Cancelled => Some("the ingest batch was cancelled"),
        IngestState::Open | IngestState::Committed | IngestState::Running => return None,
    };
    if stored && problems.is_empty() && ended.is_none() {
        return Some(IngestOutcome::Added);
    }
    let mut reasons: Vec<String> = ended.map(str::to_string).into_iter().collect();
    reasons.extend(problems);
    if !stored && reasons.is_empty() {
        reasons = members
            .iter()
            .filter(|member| member.outcome == MemberOutcome::Refused)
            .map(|member| {
                format!(
                    "{}: {}",
                    member.path,
                    member.reason.as_deref().unwrap_or("refused")
                )
            })
            .collect();
    }
    if reasons.is_empty() {
        reasons.push("nothing in the item could be stored".to_string());
    }
    Some(IngestOutcome::Failed(reasons.join("\n")))
}

/// Where a queued item's batch stands.
enum BatchStand {
    /// Still being worked on, or committed and waiting for the job.
    Pending,
    /// It never became a batch the job runs: it was not written (a crash
    /// between storing its id and creating it, or a refusal), or it was
    /// cancelled before the job read any of its files (left open when
    /// queueing failed, even if the runner stopped right after cancelling
    /// it). The item's files are not touched; it settles again.
    NeverRan,
    /// It ended this way.
    Ended(IngestOutcome),
}

/// Where the batch `batch_id` stands, cancelling it if it was left open.
///
/// A batch row that is gone altogether also counts as never run. Final
/// batches are kept for weeks, so that happens only after a crash before
/// the batch was written, or a node offline past that retention; in the
/// second case the item is ingested again and its books found as
/// duplicates.
async fn batch_stand(store: &LibraryStore, batch_id: &str) -> anyhow::Result<BatchStand> {
    let Some(id) = IngestBatchId::parse(batch_id) else {
        return Ok(BatchStand::NeverRan);
    };
    let Some(batch) = load_batch(store, &id).await? else {
        return Ok(BatchStand::NeverRan);
    };
    if batch.state == IngestState::Open {
        // An intake batch is open only between its creation and its
        // queueing in one hand-off, and hand-offs run one at a time in this
        // runner, so an open one here is one whose queueing failed. If it
        // was committed meanwhile, the cancel does nothing and the batch
        // finishes as usual.
        return Ok(if cancel_batch(store, &id).await? {
            BatchStand::NeverRan
        } else {
            BatchStand::Pending
        });
    }
    let members = batch_members(store, &id).await?;
    // Cancelled before the job read a file: either this runner cancelled
    // the open batch and stopped before releasing the item, or the batch
    // was cancelled while committed. Nothing was read, so it settles again.
    if batch.state == IngestState::Cancelled
        && members
            .iter()
            .all(|member| member.outcome == MemberOutcome::Pending)
    {
        return Ok(BatchStand::NeverRan);
    }
    Ok(outcome_of(batch.state, &members).map_or(BatchStand::Pending, BatchStand::Ended))
}

/// Finishes every item of the drop folder whose ingest batch has ended,
/// and lets every item whose batch never ran settle again.
///
/// The batch's own rows are the record, so an item finishes even when the
/// node missed the `ingest_batch_finished` event or restarted meanwhile.
/// The folder is listed at most once per call, and not at all when its
/// items are left in place.
///
/// # Returns
///
/// How many items were finished or released.
///
/// # Errors
///
/// Returns a database or listing error that stopped the whole pass, or
/// the first error among the items; every other item is still attempted.
#[doc(hidden)]
pub async fn finish_ended(folder: Folder<'_>, now_ms: u64) -> anyhow::Result<usize> {
    let pending: Vec<IntakeItemRecord> = load_intake_items(folder.store, folder.instance_id)
        .await?
        .into_values()
        .filter(|record| {
            record.batch_id.is_some()
                && match record.tracked.state {
                    bookclerk_intake::TrackedState::Queued => true,
                    bookclerk_intake::TrackedState::Cleanup => record
                        .cleanup
                        .as_ref()
                        .is_some_and(|plan| plan.next_attempt_ms <= now_ms),
                    bookclerk_intake::TrackedState::Settling
                    | bookclerk_intake::TrackedState::Done
                    | bookclerk_intake::TrackedState::Failed => false,
                }
        })
        .collect();
    let day = day_of(now_ms);
    let mut listing = ListingCache::NotYet;
    let mut finished = 0;
    let mut first_error = None;
    for record in pending {
        let Some(batch_id) = record.batch_id.as_deref() else {
            continue;
        };
        let result = match &record.cleanup {
            Some(plan) if record.tracked.state == bookclerk_intake::TrackedState::Cleanup => {
                retry_cleanup(folder, &record, batch_id, plan, &mut listing, now_ms).await
            }
            Some(_) | None => {
                finish_queued(folder, &record, batch_id, &mut listing, now_ms, &day).await
            }
        };
        match result {
            Ok(true) => finished += 1,
            Ok(false) => {}
            Err(err) => {
                warn!(
                    plugin_instance_id = folder.instance_id,
                    item = %record.item_key,
                    error = %err,
                    "finishing a drop folder item failed; trying again next pass"
                );
                first_error.get_or_insert(err);
            }
        }
    }
    match first_error {
        Some(err) if finished == 0 => Err(err),
        Some(_) | None => Ok(finished),
    }
}

/// The one listing [`finish_ended`] takes per call, or why it failed.
enum ListingCache {
    /// No ended item has needed the listing yet.
    NotYet,
    /// The folder as listed for this call.
    Listed(Listing),
    /// The listing failed; items that need it wait for the next call
    /// rather than listing again.
    Failed(String),
}

/// Finishes or releases one queued item, listing the folder into
/// `listing` the first time a finished item needs it.
///
/// # Returns
///
/// Whether the item was finished or released; `false` while its batch is
/// still pending.
///
/// # Errors
///
/// Returns a database or listing error.
async fn finish_queued(
    folder: Folder<'_>,
    record: &IntakeItemRecord,
    batch_id: &str,
    listing: &mut ListingCache,
    now_ms: u64,
    day: &str,
) -> anyhow::Result<bool> {
    match batch_stand(folder.store, batch_id).await? {
        BatchStand::Pending => Ok(false),
        BatchStand::NeverRan => {
            finish_intake_item(
                folder.store,
                folder.instance_id,
                &record.item_key,
                batch_id,
                &IntakeFinish::Retry {
                    quiet_since_ms: now_ms,
                },
            )
            .await?;
            Ok(true)
        }
        BatchStand::Ended(outcome) => {
            let empty = Listing::default();
            let listed = if folder.settings.after_ingest == AfterIngest::Leave {
                &empty
            } else {
                listing.get(folder).await?
            };
            finish_one(
                folder,
                listed,
                &record.item_key,
                batch_id,
                record.tracked.signature,
                &outcome,
                day,
                now_ms,
            )
            .await?;
            Ok(true)
        }
    }
}

impl ListingCache {
    /// The folder's listing for this call, listing it the first time.
    ///
    /// # Errors
    ///
    /// Returns the listing error, the same one for every caller of this
    /// call.
    async fn get(&mut self, folder: Folder<'_>) -> anyhow::Result<&Listing> {
        if matches!(self, Self::NotYet) {
            *self = match observe(folder.backend, folder.prefix, folder.settings).await {
                Ok(listed) => Self::Listed(listed),
                Err(err) => Self::Failed(format!("{err:#}")),
            };
        }
        match self {
            Self::Listed(listed) => Ok(listed),
            Self::Failed(reason) => anyhow::bail!("the drop folder could not be listed: {reason}"),
            Self::NotYet => anyhow::bail!("the drop folder was not listed"),
        }
    }
}

/// Retries the cleanup of one item whose earlier attempt left files (or
/// stopped before it recorded the result), once its backoff has passed.
///
/// Only the files the record names are touched: the item as listed must
/// still have the signature of the files left (or the other possible
/// remainder after an unconfirmed removal). An item that changed is a new
/// version, which the next pass settles anew; an item that is gone is
/// forgotten by the next pass.
///
/// # Returns
///
/// Whether the cleanup finished.
///
/// # Errors
///
/// Returns a database or listing error.
async fn retry_cleanup(
    folder: Folder<'_>,
    record: &IntakeItemRecord,
    batch_id: &str,
    plan: &CleanupPlan,
    listing: &mut ListingCache,
    now_ms: u64,
) -> anyhow::Result<bool> {
    let listed = listing.get(folder).await?;
    let Some(current) = listed.item(&record.item_key) else {
        // Every file left the item's place: the cleanup is complete.
        return finish_cleanup(
            folder,
            &record.item_key,
            batch_id,
            plan,
            now_ms,
            Cleanup::Removed,
        )
        .await;
    };
    if current.signature != record.tracked.signature
        && Some(current.signature) != record.alternate_signature
    {
        return Ok(false);
    }
    let cleanup = clean(folder, listed, current, &record.item_key, batch_id, plan).await;
    finish_cleanup(folder, &record.item_key, batch_id, plan, now_ms, cleanup).await
}

/// Moves or deletes the files of `item` as `plan` says, one file at a
/// time, recording progress before each one.
///
/// Before file `i` is touched the record names the files from `i` on and,
/// as the other possible remainder, the files after it. A stop between two
/// files (a crash, a restart) then leaves a listing that matches one of
/// them, so the remainder is resumed rather than settling as a new item.
async fn clean(
    folder: Folder<'_>,
    listing: &Listing,
    item: &ObservedItem,
    item_key: &str,
    batch_id: &str,
    plan: &CleanupPlan,
) -> Cleanup {
    let members = &item.members;
    for index in 0..members.len() {
        let rest = members.get(index..).unwrap_or_default();
        let after = members.get(index + 1..).unwrap_or_default();
        let progress = IntakeFinish::CleanupProgress {
            remaining: signature_of(rest, None),
            next: signature_of(after, None),
        };
        match finish_intake_item(
            folder.store,
            folder.instance_id,
            item_key,
            batch_id,
            &progress,
        )
        .await
        {
            Ok(true) => {}
            // The record moved on (a newer version replaced it): stop.
            Ok(false) => {
                return Cleanup::Stopped {
                    reason: "the item changed while it was cleaned up".to_string(),
                    remaining: rest.to_vec(),
                    moved_any: index > 0,
                }
            }
            Err(err) => {
                return Cleanup::Stopped {
                    reason: format!("recording cleanup progress failed: {err}"),
                    remaining: rest.to_vec(),
                    moved_any: index > 0,
                }
            }
        }
        let one = ObservedItem {
            members: members.get(index..=index).unwrap_or_default().to_vec(),
            ..item.clone()
        };
        let done = match &plan.action {
            CleanupAction::Move { target } => {
                relocate(
                    folder.backend,
                    folder.prefix,
                    listing,
                    Some(&one),
                    item_key,
                    target,
                )
                .await
            }
            CleanupAction::Delete => {
                remove(folder.backend, folder.prefix, listing, Some(&one)).await
            }
        };
        match done {
            Cleanup::Removed => {}
            Cleanup::Stopped { reason, .. } => {
                return Cleanup::Stopped {
                    reason,
                    remaining: rest.to_vec(),
                    moved_any: index > 0,
                }
            }
            Cleanup::Unconfirmed { reason, .. } => {
                return Cleanup::unconfirmed(reason, rest, index > 0);
            }
        }
    }
    Cleanup::Removed
}

/// Records how a cleanup attempt went: finished, or still pending with the
/// files left and the next attempt after a backoff. Writes the failure
/// note beside a failed item the first time one of its files reaches
/// `_failed/`.
///
/// # Returns
///
/// Whether the cleanup finished.
///
/// # Errors
///
/// Returns the database error.
async fn finish_cleanup(
    folder: Folder<'_>,
    item_key: &str,
    batch_id: &str,
    plan: &CleanupPlan,
    now_ms: u64,
    cleanup: Cleanup,
) -> anyhow::Result<bool> {
    let mut plan = plan.clone();
    let failure = match &plan.outcome {
        CleanupOutcome::Failed { reason } => Some(reason.clone()),
        CleanupOutcome::Added => None,
    };
    if let Some(reason) = &failure {
        if cleanup.moved_any() && !plan.note_written {
            write_note(folder.backend, folder.prefix, item_key, reason).await;
            plan.note_written = true;
        }
    }
    let lead = match &failure {
        Some(reason) => format!("{reason}\n"),
        None => "added, but ".to_string(),
    };
    let done = matches!(cleanup, Cleanup::Removed);
    let finish = match cleanup {
        Cleanup::Removed => IntakeFinish::CleanupFinished { failure },
        Cleanup::Unconfirmed {
            reason,
            with_member,
            without_member,
            ..
        } => IntakeFinish::CleanupPending {
            plan: plan.after_attempt(now_ms),
            reason: format!("{lead}{reason}"),
            remaining: with_member,
            alternate: Some(without_member),
        },
        Cleanup::Stopped {
            reason, remaining, ..
        } => IntakeFinish::CleanupPending {
            plan: plan.after_attempt(now_ms),
            reason: format!("{lead}{reason}"),
            remaining: signature_of(&remaining, None),
            alternate: None,
        },
    };
    let recorded = finish_intake_item(
        folder.store,
        folder.instance_id,
        item_key,
        batch_id,
        &finish,
    )
    .await?;
    info!(
        plugin_instance_id = folder.instance_id,
        item = item_key,
        ?finish,
        recorded,
        "drop folder cleanup attempt"
    );
    Ok(done && recorded)
}

/// How an ingest batch ended for one drop folder item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IngestOutcome {
    /// The books were added (matched or not).
    Added,
    /// Nothing was added, for this reason.
    Failed(String),
}

/// Finishes one item after its ingest batch: moves it to `_imported/<day>/`
/// or `_failed/`, deletes it, or leaves it, then records the outcome.
///
/// The item is moved or deleted only if its files still have the signature
/// that was ingested, and each move names the version that was listed; a
/// changed item is left in place and settles again.
///
/// # Arguments
///
/// * `folder` - The drop folder.
/// * `listing` - A listing taken after the batch ended; unused, and may be
///   empty, when items are left in place.
/// * `item_key` - The item.
/// * `batch_id` - The batch the item is queued on; nothing is recorded if
///   the item moved on to another.
/// * `ingested` - The signature that was handed to the batch.
/// * `outcome` - How the batch went.
/// * `day` - The `_imported/` day folder name.
/// * `now_ms` - The clock, unix milliseconds; a cleanup that stops is tried
///   again after a backoff from it.
///
/// # Errors
///
/// Returns the database error. A move or delete that fails is recorded on
/// the item as a pending cleanup with the reason: the files left are not
/// ingested again on their own, and the runner retries them.
#[allow(clippy::too_many_arguments)] // One item's whole context, as the runner holds it.
async fn finish_one(
    folder: Folder<'_>,
    listing: &Listing,
    item_key: &str,
    batch_id: &str,
    ingested: bookclerk_intake::ItemSignature,
    outcome: &IngestOutcome,
    day: &str,
    now_ms: u64,
) -> anyhow::Result<()> {
    let current = listing.item(item_key);
    let unchanged = current.filter(|item| item.signature == ingested);
    let (plan_outcome, action) = match (outcome, folder.settings.after_ingest, unchanged) {
        (IngestOutcome::Added, AfterIngest::Leave, _) | (IngestOutcome::Added, _, None) => {
            return record_finish(folder, item_key, batch_id, &IntakeFinish::Done).await;
        }
        (IngestOutcome::Failed(reason), AfterIngest::Leave, _)
        | (IngestOutcome::Failed(reason), _, None) => {
            let finish = IntakeFinish::Failed(reason.clone());
            return record_finish(folder, item_key, batch_id, &finish).await;
        }
        (IngestOutcome::Added, AfterIngest::Move, Some(_)) => (
            CleanupOutcome::Added,
            CleanupAction::Move {
                target: format!("{IMPORTED_FOLDER}/{day}"),
            },
        ),
        (IngestOutcome::Added, AfterIngest::Delete, Some(_)) => {
            (CleanupOutcome::Added, CleanupAction::Delete)
        }
        (IngestOutcome::Failed(reason), AfterIngest::Move | AfterIngest::Delete, Some(_)) => (
            CleanupOutcome::Failed {
                reason: reason.clone(),
            },
            CleanupAction::Move {
                target: FAILED_FOLDER.to_string(),
            },
        ),
    };
    let Some(item) = unchanged else {
        return Ok(());
    };
    // The plan is stored before the first file moves, so a stop between
    // two files leaves a cleanup the runner resumes rather than a
    // remainder that settles as a new item.
    let plan = CleanupPlan::new(plan_outcome, action);
    let begun = finish_intake_item(
        folder.store,
        folder.instance_id,
        item_key,
        batch_id,
        &IntakeFinish::BeginCleanup(plan.clone()),
    )
    .await?;
    if !begun {
        return Ok(());
    }
    let cleanup = clean(folder, listing, item, item_key, batch_id, &plan).await;
    finish_cleanup(folder, item_key, batch_id, &plan, now_ms, cleanup).await?;
    Ok(())
}

/// Records `finish` for an item that is not cleaned up.
///
/// # Errors
///
/// Returns the database error.
async fn record_finish(
    folder: Folder<'_>,
    item_key: &str,
    batch_id: &str,
    finish: &IntakeFinish,
) -> anyhow::Result<()> {
    let recorded =
        finish_intake_item(folder.store, folder.instance_id, item_key, batch_id, finish).await?;
    info!(
        plugin_instance_id = folder.instance_id,
        item = item_key,
        ?finish,
        recorded,
        "drop folder item finished"
    );
    Ok(())
}

/// Finishes one item the way the runner would, listing the folder for it:
/// the tests' entry point.
#[cfg(test)]
pub(crate) async fn finish_item(
    folder: Folder<'_>,
    item_key: &str,
    batch_id: &str,
    outcome: &IngestOutcome,
    day: &str,
) -> anyhow::Result<()> {
    let Some(record) = load_intake_items(folder.store, folder.instance_id)
        .await?
        .remove(item_key)
    else {
        return Ok(());
    };
    let listing = observe(folder.backend, folder.prefix, folder.settings).await?;
    finish_one(
        folder,
        &listing,
        item_key,
        batch_id,
        record.tracked.signature,
        outcome,
        day,
        now_ms(),
    )
    .await
}

/// How moving or deleting an item's members went.
#[derive(Debug)]
enum Cleanup {
    /// Every member is gone from the item's place.
    Removed,
    /// The provider returned an error after a versioned removal was attempted.
    Unconfirmed {
        /// Why the provider could not confirm the operation.
        reason: String,
        /// The signature if the provider kept the member.
        with_member: bookclerk_intake::ItemSignature,
        /// The signature if the provider removed the member.
        without_member: bookclerk_intake::ItemSignature,
        /// Whether any earlier member was confirmed moved.
        moved_any: bool,
    },
    /// A member could not be moved or deleted.
    Stopped {
        /// What went wrong, without the outcome's own prefix.
        reason: String,
        /// The members still in place.
        remaining: Vec<ItemMember>,
        /// Whether any member was moved or deleted before it stopped.
        moved_any: bool,
    },
}

impl Cleanup {
    /// Captures both outcomes before stopping, without a second provider read
    /// that might also fail or see another upload.
    fn unconfirmed(reason: String, remaining: &[ItemMember], moved_any: bool) -> Self {
        Self::Unconfirmed {
            reason,
            with_member: signature_of(remaining, None),
            without_member: signature_of(remaining.get(1..).unwrap_or_default(), None),
            moved_any,
        }
    }

    /// Whether any member left the item's place.
    fn moved_any(&self) -> bool {
        match self {
            Self::Removed => true,
            Self::Stopped { moved_any, .. } | Self::Unconfirmed { moved_any, .. } => *moved_any,
        }
    }
}

/// Moves every member of `item` from `item_key` to `<target>/<item_key>`,
/// never replacing a file already there, and only the version the listing
/// saw where it gave an ETag.
async fn relocate(
    backend: &dyn StorageBackend,
    prefix: &str,
    listing: &Listing,
    item: Option<&ObservedItem>,
    item_key: &str,
    target: &str,
) -> Cleanup {
    let Some(item) = item else {
        return Cleanup::Removed;
    };
    for (index, member) in item.members.iter().enumerate() {
        let Some(rest) = member.key.strip_prefix(item_key) else {
            continue;
        };
        let options = MoveOptions {
            no_overwrite: true,
            if_source_match: listing.etags.get(&member.key).cloned(),
        };
        let from = format!("{prefix}{}", member.key);
        let to = format!("{prefix}{target}/{item_key}{rest}");
        let capabilities = backend.capabilities();
        // Only the copy-then-delete path can lose the reply to a removal
        // that happened; every other failure left the source in place.
        let mut via_delete = !(capabilities.conditioned_move && options.if_source_match.is_some())
            && capabilities.delete_if_match;
        let moved = if capabilities.conditioned_move && options.if_source_match.is_some() {
            // The backend binds its own move to the listed version (a local
            // claim and rename), which keeps a same-device move a rename.
            match backend.move_object(&from, &to, &options).await {
                // Where the backend cannot rename exclusively (a local move
                // across devices or onto a network share) it copies, keeps
                // the source and reports a conflict: finish that move
                // through the listed identity when the copy holds exactly
                // the listed bytes.
                Err(StorageError::Conflict(conflict)) if capabilities.delete_if_match => {
                    via_delete = true;
                    finish_copied_move(backend, &from, &to, options.if_source_match.as_deref())
                        .await
                        .map_err(|removal| removal.unwrap_or(StorageError::Conflict(conflict)))
                }
                other => other.map(|_| ()),
            }
        } else if capabilities.delete_if_match {
            // Read the listed version and remove it through the provider's
            // precondition. A native move need not offer this guarantee.
            if options.if_source_match.is_none() {
                Err(StorageError::Conflict(format!(
                    "{from} has no listed identity"
                )))
            } else {
                match bookclerk_storage::intent::fallback_move(backend, &from, &to, &options).await
                {
                    // An earlier attempt may have stopped after its copy
                    // and before it removed the source: finish that move
                    // when the target holds exactly the listed bytes.
                    Err(StorageError::Conflict(conflict)) => {
                        finish_copied_move(backend, &from, &to, options.if_source_match.as_deref())
                            .await
                            .map_err(|removal| removal.unwrap_or(StorageError::Conflict(conflict)))
                    }
                    other => other.map(|_| ()),
                }
            }
        } else {
            backend.move_object(&from, &to, &options).await.map(|_| ())
        };
        if let Err(err) = moved {
            // A failure other than a conflict may have lost the reply to a
            // move or removal that happened. The delete path cannot tell;
            // a native move can, by whether the listed source is still there.
            let uncertain = !matches!(
                err,
                StorageError::Conflict(_) | StorageError::Unsupported(_)
            ) && (via_delete
                || !source_still_listed(backend, &from, options.if_source_match.as_deref()).await);
            if uncertain {
                return Cleanup::unconfirmed(
                    format!("moving {} to {target}/ failed: {err}", member.key),
                    &item.members[index..],
                    index > 0,
                );
            }
            return Cleanup::Stopped {
                reason: format!("moving {} to {target}/ failed: {err}", member.key),
                remaining: item.members.get(index..).unwrap_or_default().to_vec(),
                moved_any: index > 0,
            };
        }
    }
    Cleanup::Removed
}

/// Finishes a move whose copy already landed: when `to` holds the same
/// bytes as the listed version of `from` and every metadata field it
/// carries, removes `from` through its listed identity.
///
/// A move copies, then deletes the source; a stop between the two leaves
/// both, and the retried move's no-overwrite copy then conflicts with the
/// earlier copy. Comparing the bytes (not names or ETags, which a copy may
/// change) tells that copy from an unrelated file, which is never touched.
/// The copy may also have stopped after the body and before its metadata,
/// so the source stays until nothing would be lost with it
/// ([`keeps_metadata`]).
///
/// # Arguments
///
/// * `backend` - The drop folder's storage.
/// * `from` - The source key, under the prefix.
/// * `to` - The target key, under the prefix.
/// * `listed` - The source's listed ETag; without one nothing is removed.
///
/// # Errors
///
/// Returns `Err(None)` when the target is not a full copy of the listed source
/// or reading either fails, so the caller keeps its conflict. Returns
/// `Err(Some(err))` with the removal's own error when the source matched
/// but removing it failed: a lost reply may hide a removal that landed, so
/// the caller must treat it as unconfirmed, not as a conflict.
async fn finish_copied_move(
    backend: &dyn StorageBackend,
    from: &str,
    to: &str,
    listed: Option<&str>,
) -> Result<(), Option<StorageError>> {
    let listed = listed.ok_or(None)?;
    let (source, source_body) = backend.get_stream(from, None).await.map_err(|_| None)?;
    if source.etag.as_deref() != Some(listed) {
        return Err(None);
    }
    let (target, target_body) = backend.get_stream(to, None).await.map_err(|_| None)?;
    if target.size != source.size || !keeps_metadata(&source, &target) {
        return Err(None);
    }
    if !same_bytes(source_body, target_body)
        .await
        .map_err(|_| None)?
    {
        return Err(None);
    }
    backend.delete_if_match(from, listed).await.map_err(Some)?;
    info!(
        from,
        to, "finished a drop folder move whose copy had already landed"
    );
    Ok(())
}

/// Whether `from` still holds the listed object.
///
/// With a listed ETag the source must still carry it; without one it only
/// has to exist. A probe that fails for another reason than a missing
/// object counts as not listed, so the caller treats the move as uncertain.
///
/// # Arguments
///
/// * `backend` - The drop folder's storage.
/// * `from` - The source key, under the prefix.
/// * `listed` - The source's listed ETag, when the listing had one.
async fn source_still_listed(
    backend: &dyn StorageBackend,
    from: &str,
    listed: Option<&str>,
) -> bool {
    match backend.probe(from).await {
        Ok(probe) => listed.is_none_or(|etag| probe.etag.as_deref() == Some(etag)),
        Err(_) => false,
    }
}

/// Whether `archive` carries every metadata field `source` does, so removing
/// the source loses none.
///
/// Fields the copy itself rewrites are left out: it clears the publication
/// token and records its own length and digest (the bodies are compared byte
/// for byte separately). A field only the archive has, such as the content
/// type a provider fills in, loses nothing either.
///
/// # Arguments
///
/// * `source` - The dropped object, as opened for the byte comparison.
/// * `archive` - The archived copy, likewise.
fn keeps_metadata(
    source: &bookclerk_storage::ObjectProbe,
    archive: &bookclerk_storage::ObjectProbe,
) -> bool {
    /// A probe's content type: the provider's own, else the stored one.
    fn content_type(probe: &bookclerk_storage::ObjectProbe) -> Option<&String> {
        probe
            .content_type
            .as_ref()
            .or(probe.meta.content_type.as_ref())
    }
    // Named in full, so a new field has to be placed here too.
    let bookclerk_storage::ObjectMeta {
        content_type: _,
        content_length: _,
        asin,
        title,
        creation_time,
        last_write_time,
        sha256_hex: _,
        commit_token: _,
    } = &source.meta;
    let kept = &archive.meta;
    [
        (content_type(source), content_type(archive)),
        (asin.as_ref(), kept.asin.as_ref()),
        (title.as_ref(), kept.title.as_ref()),
        (creation_time.as_ref(), kept.creation_time.as_ref()),
        (last_write_time.as_ref(), kept.last_write_time.as_ref()),
    ]
    .into_iter()
    .all(|(from, to)| from.is_none() || from == to)
}

/// Whether two readers yield the same bytes to their ends.
///
/// # Errors
///
/// Returns the first read error from either reader.
async fn same_bytes(
    mut left: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
    mut right: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
) -> std::io::Result<bool> {
    use tokio::io::AsyncReadExt;
    /// Bytes compared per step.
    const CHUNK: usize = 64 * 1024;
    let mut a = vec![0_u8; CHUNK];
    let mut b = vec![0_u8; CHUNK];
    loop {
        let read = left.read(&mut a).await?;
        let Some(chunk) = a.get(..read) else {
            return Ok(false);
        };
        let Some(other) = b.get_mut(..read) else {
            return Ok(false);
        };
        if read == 0 {
            return Ok(right.read(&mut b).await? == 0);
        }
        if right.read_exact(other).await.is_err() {
            return Ok(false);
        }
        if chunk != &other[..] {
            return Ok(false);
        }
    }
}

/// Deletes every member of `item`, skipping one whose ETag no longer
/// matches the listing (it was replaced since).
async fn remove(
    backend: &dyn StorageBackend,
    prefix: &str,
    listing: &Listing,
    item: Option<&ObservedItem>,
) -> Cleanup {
    let Some(item) = item else {
        return Cleanup::Removed;
    };
    for (index, member) in item.members.iter().enumerate() {
        let key = format!("{prefix}{}", member.key);
        let stopped = |reason: String| Cleanup::Stopped {
            reason,
            remaining: item.members.get(index..).unwrap_or_default().to_vec(),
            moved_any: index > 0,
        };
        if backend.capabilities().delete_if_match {
            let Some(listed) = listing.etags.get(&member.key) else {
                return stopped(format!("{} has no listed identity", member.key));
            };
            if let Err(err) = backend.delete_if_match(&key, listed).await {
                let reason = format!("deleting {} failed: {err}", member.key);
                if matches!(
                    err,
                    StorageError::Conflict(_) | StorageError::Unsupported(_)
                ) {
                    return stopped(reason);
                }
                return Cleanup::unconfirmed(reason, &item.members[index..], index > 0);
            }
            continue;
        }
        if let Some(listed) = listing.etags.get(&member.key) {
            match backend.head(&key).await {
                Ok(Some(probe)) if probe.etag.as_deref() == Some(listed.as_str()) => {}
                Ok(Some(_)) => {
                    return stopped(format!("{} changed since it was listed", member.key));
                }
                Ok(None) => continue,
                Err(err) => return stopped(format!("checking {} failed: {err}", member.key)),
            }
        }
        if let Err(err) = backend.delete(&key).await {
            return stopped(format!("deleting {} failed: {err}", member.key));
        }
    }
    Cleanup::Removed
}

/// Writes `reason` beside an item moved to `_failed/`, never over a file
/// already there: it takes the first free name of
/// `<item>.bookclerk-error.txt`, `<item>.bookclerk-error-2.txt`, ….
async fn write_note(backend: &dyn StorageBackend, prefix: &str, item_key: &str, reason: &str) {
    for attempt in 1..=NOTE_NAMES {
        let suffix = if attempt == 1 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let note = format!("{prefix}{FAILED_FOLDER}/{item_key}.bookclerk-error{suffix}.txt");
        let body = std::io::Cursor::new(format!("{reason}\n").into_bytes());
        match backend
            .put_stream_conditional(
                &note,
                Box::pin(body),
                bookclerk_storage::ObjectMeta {
                    content_type: Some("text/plain".into()),
                    ..bookclerk_storage::ObjectMeta::default()
                },
                &WriteCondition::IfNoneMatch,
            )
            .await
        {
            Ok(_) => return,
            Err(StorageError::Conflict(_)) => {}
            Err(err) => {
                warn!(error = %err, "could not write the drop folder error note");
                return;
            }
        }
    }
    warn!(
        item = item_key,
        "every name for the drop folder error note is taken"
    );
}

/// The name of the `_imported/` day folder for `date`, as `YYYY-MM-DD`.
fn day_folder(date: chrono::NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

/// Deletes the files of `_imported/` day folders older than
/// `prune_imported_days`, when that setting is on.
///
/// Only keys under `_imported/<YYYY-MM-DD>/` are touched; anything else
/// under `_imported/` was not put there by Bookclerk and stays.
///
/// # Returns
///
/// How many files were deleted.
///
/// # Errors
///
/// Returns the listing error, or an error for a listing that repeats a
/// cursor; a failed delete is logged and retried on the next prune.
async fn prune_imported(
    backend: &dyn StorageBackend,
    prefix: &str,
    settings: &IntakeSettings,
    today: chrono::NaiveDate,
) -> anyhow::Result<usize> {
    let Some(days) = settings.prune_imported_days else {
        return Ok(0);
    };
    if settings.after_ingest != AfterIngest::Move {
        return Ok(0);
    }
    let Some(oldest_kept) = today.checked_sub_days(chrono::Days::new(u64::from(days))) else {
        return Ok(0);
    };
    let root = format!("{prefix}{IMPORTED_FOLDER}/");
    let mut expired = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = backend
            .list_hinted(&ListRequest {
                prefix: root.clone(),
                cursor: cursor.clone(),
                limit: MAX_LIST_PAGE,
                with_signatures: backend.capabilities().delete_if_match,
                modified_since_ms: None,
            })
            .await?;
        for info in &page.page.objects {
            let Some((day, _)) = info
                .key
                .strip_prefix(&root)
                .and_then(|rest| rest.split_once('/'))
            else {
                continue;
            };
            let Ok(date) = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d") else {
                continue;
            };
            if day_folder(date) == day && date < oldest_kept {
                expired.push((info.key.clone(), info.etag.clone()));
            }
        }
        cursor = next_cursor(&mut seen, page.page.next_cursor)?;
        if cursor.is_none() {
            break;
        }
    }
    let mut deleted = 0;
    for (key, etag) in expired {
        let removal = if backend.capabilities().delete_if_match {
            let Some(expected) = etag.filter(|s| !s.is_empty()) else {
                continue;
            };
            backend.delete_if_match(&key, &expected).await
        } else {
            backend.delete(&key).await
        };
        match removal {
            Ok(()) => deleted += 1,
            Err(err) => warn!(key = %key, error = %err, "could not prune an imported file"),
        }
    }
    Ok(deleted)
}

/// How often a folder's `_imported/` is pruned, at most.
const PRUNE_EVERY_MS: u64 = 60 * 60 * 1_000;

/// When each drop folder on this node was last listed, and its change-feed
/// cursor.
#[derive(Debug, Default)]
struct FolderClock {
    /// Unix milliseconds of the last full pass; zero before the first.
    last_pass_ms: u64,
    /// The folder's change-feed cursor, when it has a feed.
    feed_cursor: Option<String>,
    /// Earliest time an item that was settling at the last pass can be
    /// ready, unix milliseconds; zero when none was settling.
    next_ready_ms: u64,
    /// Unix milliseconds of the last `_imported/` prune; zero before the
    /// first.
    last_prune_ms: u64,
    /// Whether the folder's storage was found to delete only a listed
    /// version, and the config revision it was asked under; `None` until it
    /// answers.
    deletes_listed_version: Option<(i64, bool)>,
}

impl FolderClock {
    /// The folder's settings with the cleanup its storage can do safely.
    ///
    /// Storage whose plugin declares a version-checked delete is asked once
    /// per config revision whether its service enforces it, before anything
    /// is copied to an archive. An answer that did not arrive leaves the
    /// settings as they are (the cleanup itself still refuses an unchecked
    /// delete) and is asked for again on the next pass.
    ///
    /// # Arguments
    ///
    /// * `intake` - The drop folder.
    /// * `settings` - Its stored settings.
    async fn supported_settings(
        &mut self,
        intake: &DeployedIntake,
        settings: IntakeSettings,
    ) -> IntakeSettings {
        let mut capabilities = intake.backend.capabilities();
        if settings.after_ingest == AfterIngest::Leave || !capabilities.delete_if_match {
            return intake.settings.effective_intake(settings, capabilities);
        }
        let revision = intake.settings.config_revision;
        let known = self
            .deletes_listed_version
            .filter(|(asked, _)| *asked == revision)
            .map(|(_, answer)| answer);
        let answer = match known {
            Some(answer) => answer,
            None => {
                match enforces_delete_if_match(intake.backend.as_ref(), &intake.settings.prefix)
                    .await
                {
                    Ok(answer) => {
                        self.deletes_listed_version = Some((revision, answer));
                        if !answer {
                            warn!(
                                plugin_instance_id = %intake.id.as_str(),
                                "this drop folder's storage cannot delete only the listed version of a file, so files stay in place after ingest"
                            );
                        }
                        answer
                    }
                    Err(err) => {
                        debug!(
                            plugin_instance_id = %intake.id.as_str(),
                            error = %err,
                            "could not ask the drop folder's storage about version-checked deletes"
                        );
                        true
                    }
                }
            }
        };
        capabilities.delete_if_match = answer;
        intake.settings.effective_intake(settings, capabilities)
    }
}

/// Starts the runner: every [`TICK`] it passes over each drop folder this
/// node runs whose listing is due, whose change feed has news, or whose
/// settling item may now be ready.
#[doc(hidden)]
pub fn spawn_intake_runner(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("intake", async move {
        let mut clocks: BTreeMap<String, FolderClock> = BTreeMap::new();
        loop {
            tokio::time::sleep(TICK).await;
            let intakes = state.storage_registry().await.intakes();
            clocks.retain(|id, _| intakes.iter().any(|intake| intake.id.as_str() == id));
            let library = state.library_snapshot().await;
            for intake in intakes {
                let id = intake.id.as_str().to_string();
                let settings = match intake_settings_cached(&library, &id).await {
                    Ok(Some(settings)) => settings,
                    Ok(None) => continue,
                    Err(err) => {
                        warn!(plugin_instance_id = %id, error = %err, "drop folder settings unreadable");
                        continue;
                    }
                };
                let clock = clocks.entry(id.clone()).or_default();
                let settings = clock.supported_settings(&intake, settings).await;
                let folder = Folder {
                    store: &library,
                    instance_id: &id,
                    backend: intake.backend.as_ref(),
                    prefix: &intake.settings.prefix,
                    settings: &settings,
                };
                let feed_news = match intake
                    .backend
                    .changes(clock.feed_cursor.as_deref(), FEED_PAGE)
                    .await
                {
                    Ok(Some(page)) => {
                        let news = !page.changes.is_empty() || !page.complete;
                        clock.feed_cursor = Some(page.cursor);
                        news
                    }
                    Ok(None) => false,
                    Err(err) => {
                        debug!(plugin_instance_id = %id, error = %err, "drop folder change feed");
                        clock.feed_cursor = None;
                        true
                    }
                };
                if settings.prune_imported_days.is_some()
                    && now_ms().saturating_sub(clock.last_prune_ms) >= PRUNE_EVERY_MS
                {
                    clock.last_prune_ms = now_ms();
                    let today = chrono::Utc::now().date_naive();
                    match prune_imported(folder.backend, folder.prefix, &settings, today).await {
                        Ok(0) => {}
                        Ok(deleted) => {
                            info!(plugin_instance_id = %id, deleted, "pruned imported files");
                        }
                        Err(err) => {
                            warn!(plugin_instance_id = %id, error = %err, "drop folder prune failed");
                        }
                    }
                }
                match finish_ended(folder, now_ms()).await {
                    Ok(0) => {}
                    Ok(finished) => {
                        info!(plugin_instance_id = %id, finished, "drop folder items finished");
                    }
                    Err(err) => {
                        warn!(plugin_instance_id = %id, error = %err, "finishing drop folder items failed");
                    }
                }
                let started_ms = now_ms();
                let interval_ms = u64::from(settings.scan_interval_seconds) * 1_000;
                let due = clock.last_pass_ms == 0
                    || started_ms.saturating_sub(clock.last_pass_ms) >= interval_ms
                    || feed_news
                    || (clock.next_ready_ms != 0 && started_ms >= clock.next_ready_ms);
                if !due {
                    continue;
                }
                match run_pass(folder, &now_ms, Some(&QueueHandOff { state: &state })).await {
                    Ok(report) => {
                        clock.last_pass_ms = started_ms;
                        clock.next_ready_ms =
                            next_ready(&library, &id, &settings, report.evaluated_ms).await;
                        if !report.queued.is_empty() || !report.unassigned.is_empty() {
                            info!(plugin_instance_id = %id, ?report, "drop folder pass");
                        }
                    }
                    Err(err) => {
                        warn!(plugin_instance_id = %id, error = %err, "drop folder pass failed");
                    }
                }
            }
        }
    });
}

/// The earliest time after `evaluated_ms` at which a settling item of the
/// folder may be ready, or zero.
///
/// `evaluated_ms` is the time the last pass judged its items against, so a
/// deadline that passed while that pass was still running is kept and
/// starts a listing soon. A deadline at or before it belongs to an item
/// the pass looked at and could not hand off (its patron folder names nobody, or it is over the
/// member cap); it waits for the next listing on the folder's interval
/// rather than starting a listing every tick.
async fn next_ready(
    store: &LibraryStore,
    instance_id: &str,
    settings: &IntakeSettings,
    evaluated_ms: u64,
) -> u64 {
    let settle_ms = u64::from(settings.settle_seconds) * 1_000;
    load_intake_items(store, instance_id)
        .await
        .map(|records| {
            records
                .values()
                .filter(|record| record.tracked.state == bookclerk_intake::TrackedState::Settling)
                .map(|record| record.tracked.quiet_since_ms.saturating_add(settle_ms))
                .filter(|ready_ms| *ready_ms > evaluated_ms)
                .min()
                .unwrap_or(0)
        })
        .unwrap_or(0)
}

/// The current time in unix milliseconds.
fn now_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_control_plane::{create_plugin_instance, ConfigActor};
    use bookclerk_intake::TrackedState;
    use bookclerk_storage::{
        ByteRange, ConditionalPutResult, HintedListPage, ListPage, LocalFsBackend, MoveResult,
        ObjectMeta, ObjectProbe, PutStreamResult, Result as StorageResult, StorageCapabilities,
    };
    use bytes::Bytes;
    use std::pin::Pin;
    use std::sync::Mutex;
    use tokio::io::AsyncRead;

    /// Records submissions and accepts them.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<IntakeSubmission>>);

    impl Recorder {
        /// The batch id the item with `key` was handed to.
        fn batch_of(&self, key: &str) -> String {
            self.0
                .lock()
                .unwrap()
                .iter()
                .find(|submission| submission.item_key == key)
                .map(|submission| submission.batch_id.as_str().to_string())
                .unwrap()
        }
    }

    #[async_trait]
    impl IngestHandOff for Recorder {
        async fn submit(&self, submission: IntakeSubmission) -> Result<(), HandOffError> {
            self.0
                .lock()
                .map_err(|_| HandOffError::Unavailable(anyhow::anyhow!("poisoned")))?
                .push(submission);
            Ok(())
        }
    }

    /// The drop folder `id` over `backend`, with no prefix.
    fn folder<'a>(
        store: &'a LibraryStore,
        id: &'a str,
        backend: &'a dyn StorageBackend,
        settings: &'a IntakeSettings,
    ) -> Folder<'a> {
        Folder {
            store,
            instance_id: id,
            backend,
            prefix: "",
            settings,
        }
    }

    async fn store_and_folder() -> (LibraryStore, String) {
        let store = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        );
        let operator = ConfigActor::Operator {
            id: "operator:test".into(),
        };
        let id = create_plugin_instance(&store, &operator, "local", "Drop")
            .await
            .unwrap()
            .id
            .as_str()
            .to_string();
        (store, id)
    }

    fn write(dir: &std::path::Path, rel: &str, body: &[u8]) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    /// A bucket that withholds one object's identity and replaces another
    /// immediately after listing it. Cleanup must name the listed version.
    #[derive(Clone)]
    struct VersionedBucket(LocalFsBackend);

    #[async_trait]
    impl StorageBackend for VersionedBucket {
        fn name(&self) -> &'static str {
            "versioned-bucket"
        }

        fn clone_box(&self) -> Box<dyn StorageBackend> {
            Box::new(self.clone())
        }

        fn capabilities(&self) -> StorageCapabilities {
            StorageCapabilities {
                delete_if_match: true,
                checked_write: true,
                ..StorageCapabilities::default()
            }
        }

        async fn list_hinted(&self, request: &ListRequest) -> StorageResult<HintedListPage> {
            assert!(request.with_signatures);
            let mut listing = self.0.list_hinted(request).await?;
            for object in &mut listing.page.objects {
                if object.key.ends_with("unidentified.m4b") {
                    object.etag = None;
                } else if object.key.ends_with("replaced.m4b") {
                    self.0
                        .put(
                            &object.key,
                            Bytes::from_static(b"replacement"),
                            ObjectMeta::default(),
                        )
                        .await?;
                }
            }
            Ok(listing)
        }

        async fn delete_if_match(&self, key: &str, expected: &str) -> StorageResult<()> {
            if self.0.probe(key).await?.etag.as_deref() == Some(expected) {
                if key.ends_with("unconfirmed.mp3") {
                    return Err(StorageError::Remote("no delete response".into()));
                }
                self.0.delete(key).await?;
                if key.ends_with("lost-reply.mp3") {
                    return Err(StorageError::Remote("no delete response".into()));
                }
                return Ok(());
            }
            Err(StorageError::Conflict(format!(
                "listed version of {key} was replaced"
            )))
        }

        async fn delete(&self, key: &str) -> StorageResult<()> {
            panic!("key-only delete of {key}");
        }

        async fn move_object(
            &self,
            from: &str,
            _: &str,
            _: &MoveOptions,
        ) -> StorageResult<MoveResult> {
            panic!("unconditioned native move of {from}");
        }

        async fn put(&self, key: &str, data: Bytes, meta: ObjectMeta) -> StorageResult<()> {
            self.0.put(key, data, meta).await
        }

        async fn get(&self, key: &str) -> StorageResult<Bytes> {
            self.0.get(key).await
        }

        async fn exists(&self, key: &str) -> StorageResult<bool> {
            self.0.exists(key).await
        }

        async fn probe(&self, key: &str) -> StorageResult<ObjectProbe> {
            self.0.probe(key).await
        }

        async fn copy(&self, from: &str, to: &str) -> StorageResult<()> {
            self.0.copy(from, to).await
        }

        async fn list_page(
            &self,
            prefix: &str,
            cursor: Option<&str>,
            limit: u32,
        ) -> StorageResult<ListPage> {
            self.0.list_page(prefix, cursor, limit).await
        }

        async fn get_stream(
            &self,
            key: &str,
            range: Option<ByteRange>,
        ) -> StorageResult<(ObjectProbe, Pin<Box<dyn AsyncRead + Send>>)> {
            self.0.get_stream(key, range).await
        }

        async fn put_stream(
            &self,
            key: &str,
            body: Pin<Box<dyn AsyncRead + Send>>,
            meta: ObjectMeta,
        ) -> StorageResult<PutStreamResult> {
            self.0.put_stream(key, body, meta).await
        }

        async fn put_stream_conditional(
            &self,
            key: &str,
            body: Pin<Box<dyn AsyncRead + Send>>,
            meta: ObjectMeta,
            condition: &WriteCondition,
        ) -> StorageResult<ConditionalPutResult> {
            self.0
                .put_stream_conditional(key, body, meta, condition)
                .await
        }
    }

    /// A local disk whose native move of a `lost-native` file completes and
    /// then loses its reply.
    #[derive(Clone)]
    struct LostNativeMoveReply(LocalFsBackend);

    #[async_trait]
    impl StorageBackend for LostNativeMoveReply {
        fn name(&self) -> &'static str {
            "lost-native-move-reply"
        }

        fn clone_box(&self) -> Box<dyn StorageBackend> {
            Box::new(self.clone())
        }

        fn capabilities(&self) -> StorageCapabilities {
            self.0.capabilities()
        }

        async fn list_hinted(&self, request: &ListRequest) -> StorageResult<HintedListPage> {
            self.0.list_hinted(request).await
        }

        async fn delete_if_match(&self, key: &str, expected: &str) -> StorageResult<()> {
            self.0.delete_if_match(key, expected).await
        }

        async fn delete(&self, key: &str) -> StorageResult<()> {
            self.0.delete(key).await
        }

        async fn move_object(
            &self,
            from: &str,
            to: &str,
            options: &MoveOptions,
        ) -> StorageResult<MoveResult> {
            let moved = self.0.move_object(from, to, options).await?;
            if from.contains("lost-native") {
                return Err(StorageError::Remote("no move response".into()));
            }
            Ok(moved)
        }

        async fn put(&self, key: &str, data: Bytes, meta: ObjectMeta) -> StorageResult<()> {
            self.0.put(key, data, meta).await
        }

        async fn get(&self, key: &str) -> StorageResult<Bytes> {
            self.0.get(key).await
        }

        async fn exists(&self, key: &str) -> StorageResult<bool> {
            self.0.exists(key).await
        }

        async fn probe(&self, key: &str) -> StorageResult<ObjectProbe> {
            self.0.probe(key).await
        }

        async fn copy(&self, from: &str, to: &str) -> StorageResult<()> {
            self.0.copy(from, to).await
        }

        async fn list_page(
            &self,
            prefix: &str,
            cursor: Option<&str>,
            limit: u32,
        ) -> StorageResult<ListPage> {
            self.0.list_page(prefix, cursor, limit).await
        }

        async fn get_stream(
            &self,
            key: &str,
            range: Option<ByteRange>,
        ) -> StorageResult<(ObjectProbe, Pin<Box<dyn AsyncRead + Send>>)> {
            self.0.get_stream(key, range).await
        }

        async fn put_stream(
            &self,
            key: &str,
            body: Pin<Box<dyn AsyncRead + Send>>,
            meta: ObjectMeta,
        ) -> StorageResult<PutStreamResult> {
            self.0.put_stream(key, body, meta).await
        }

        async fn put_stream_conditional(
            &self,
            key: &str,
            body: Pin<Box<dyn AsyncRead + Send>>,
            meta: ObjectMeta,
            condition: &WriteCondition,
        ) -> StorageResult<ConditionalPutResult> {
            self.0
                .put_stream_conditional(key, body, meta, condition)
                .await
        }
    }

    /// A native move that completed but lost its reply leaves the rest of
    /// the item unconfirmed, so a later pass does not offer it again; a
    /// native move that failed with the source in place is a plain stop.
    #[tokio::test]
    async fn a_lost_native_move_reply_stays_unconfirmed() {
        let prefix = "drop/";
        for (first, moved) in [("01-lost-native.mp3", true), ("01-plain.mp3", false)] {
            let dir = tempfile::tempdir().unwrap();
            write(dir.path(), &format!("drop/Book/{first}"), b"first");
            write(dir.path(), "drop/Book/02.mp3", b"second");
            if !moved {
                // An occupied archive name refuses the move with the source kept.
                write(
                    dir.path(),
                    &format!("drop/_imported/2026-11-20/Book/{first}"),
                    b"other",
                );
            }
            let backend = LostNativeMoveReply(
                LocalFsBackend::new(dir.path().to_owned())
                    .unwrap()
                    .with_fs_kind(bookclerk_storage::fs_kind::FsKind::Local),
            );
            let settings = IntakeSettings::for_patron(1);
            let listing = observe(&backend, prefix, &settings).await.unwrap();
            let item = listing.item("Book").unwrap();
            let result = relocate(
                &backend,
                prefix,
                &listing,
                Some(item),
                "Book",
                "_imported/2026-11-20",
            )
            .await;
            if moved {
                assert!(matches!(result, Cleanup::Unconfirmed { .. }), "{result:?}");
                assert!(!dir.path().join(format!("drop/Book/{first}")).exists());
            } else {
                assert!(matches!(result, Cleanup::Stopped { .. }), "{result:?}");
                assert!(dir.path().join(format!("drop/Book/{first}")).exists());
            }
            assert!(dir.path().join("drop/Book/02.mp3").exists());
        }
    }

    /// Three objects in one prefix: stable, replaced after listing, and
    /// lacking a provider identity despite having a content signature.
    fn versioned_bucket(dir: &std::path::Path, prefix: &str) -> VersionedBucket {
        for key in ["stable.m4b", "replaced.m4b", "unidentified.m4b"] {
            write(dir, &format!("{prefix}{key}"), b"original");
        }
        VersionedBucket(LocalFsBackend::new(dir.to_owned()).unwrap())
    }

    #[tokio::test]
    async fn bucket_moves_and_deletes_only_the_listed_source_version() {
        let prefix = "drop/";
        for policy in [AfterIngest::Move, AfterIngest::Delete] {
            let dir = tempfile::tempdir().unwrap();
            let bucket = versioned_bucket(dir.path(), prefix);
            let settings = IntakeSettings {
                after_ingest: policy,
                ..IntakeSettings::for_patron(1)
            };
            let listing = observe(&bucket, prefix, &settings).await.unwrap();
            for key in ["stable.m4b", "replaced.m4b", "unidentified.m4b"] {
                let item = listing.item(key).unwrap();
                let result = if policy == AfterIngest::Move {
                    relocate(
                        &bucket,
                        prefix,
                        &listing,
                        Some(item),
                        key,
                        "_imported/2026-11-20",
                    )
                    .await
                } else {
                    remove(&bucket, prefix, &listing, Some(item)).await
                };
                let archive = dir.path().join("drop/_imported/2026-11-20").join(key);
                let source = dir.path().join(prefix).join(key);
                if key == "stable.m4b" {
                    assert!(matches!(result, Cleanup::Removed), "{result:?}");
                    assert!(!source.exists());
                    if policy == AfterIngest::Move {
                        assert_eq!(std::fs::read(archive).unwrap(), b"original");
                    }
                } else {
                    assert!(
                        matches!(
                            result,
                            Cleanup::Stopped {
                                moved_any: false,
                                ..
                            }
                        ),
                        "{result:?}"
                    );
                    let kept: &[u8] = if key == "replaced.m4b" {
                        b"replacement"
                    } else {
                        b"original"
                    };
                    assert_eq!(std::fs::read(source).unwrap(), kept);
                    assert!(!archive.exists());
                }
            }
        }
    }

    /// A bucket move that stopped after its copy finishes on the retry when
    /// the target is a copy of the listed source, and never touches a
    /// different file already at the target.
    #[tokio::test]
    async fn a_bucket_move_that_stopped_after_its_copy_is_finished() {
        let prefix = "drop/";
        for (archived, finished) in [(&b"original"[..], true), (&b"someone else"[..], false)] {
            let dir = tempfile::tempdir().unwrap();
            let bucket = versioned_bucket(dir.path(), prefix);
            write(dir.path(), "drop/_imported/2026-11-20/stable.m4b", archived);
            let settings = IntakeSettings::for_patron(1);
            let listing = observe(&bucket, prefix, &settings).await.unwrap();
            let item = listing.item("stable.m4b").unwrap();
            let result = relocate(
                &bucket,
                prefix,
                &listing,
                Some(item),
                "stable.m4b",
                "_imported/2026-11-20",
            )
            .await;
            let source = dir.path().join("drop/stable.m4b");
            let archive = dir.path().join("drop/_imported/2026-11-20/stable.m4b");
            assert_eq!(std::fs::read(&archive).unwrap(), archived);
            if finished {
                assert!(matches!(result, Cleanup::Removed), "{result:?}");
                assert!(!source.exists());
            } else {
                assert!(matches!(result, Cleanup::Stopped { .. }), "{result:?}");
                assert_eq!(std::fs::read(&source).unwrap(), b"original");
            }
        }
    }

    /// An archive copy with the listed bytes finishes the move only when it
    /// also carries the source's metadata; the copy's own cleared
    /// publication token does not count.
    #[tokio::test]
    async fn a_bucket_move_keeps_a_source_whose_copy_lacks_its_metadata() {
        let prefix = "drop/";
        let titled = |title: Option<&str>, token: Option<&str>| ObjectMeta {
            title: title.map(Into::into),
            commit_token: token.map(Into::into),
            ..ObjectMeta::default()
        };
        for (archived, finished) in [
            (titled(None, None), false),
            (titled(Some("Another"), None), false),
            (titled(Some("Book"), None), true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let bucket = VersionedBucket(LocalFsBackend::new(dir.path().to_owned()).unwrap());
            let body = Bytes::from_static(b"original");
            let source = "drop/stable.m4b";
            let archive = "drop/_imported/2026-11-20/stable.m4b";
            bucket
                .put(source, body.clone(), titled(Some("Book"), Some("token")))
                .await
                .unwrap();
            bucket.put(archive, body, archived).await.unwrap();
            let settings = IntakeSettings::for_patron(1);
            let listing = observe(&bucket, prefix, &settings).await.unwrap();
            let result = relocate(
                &bucket,
                prefix,
                &listing,
                Some(listing.item("stable.m4b").unwrap()),
                "stable.m4b",
                "_imported/2026-11-20",
            )
            .await;
            if finished {
                assert!(matches!(result, Cleanup::Removed), "{result:?}");
                assert!(!bucket.exists(source).await.unwrap());
            } else {
                assert!(matches!(result, Cleanup::Stopped { .. }), "{result:?}");
                let kept = bucket.probe(source).await.unwrap();
                assert_eq!(kept.meta.title.as_deref(), Some("Book"));
            }
        }
    }

    /// Finishing a copied move whose removal lands but loses its reply
    /// stays unconfirmed, so the later members keep both remainders.
    #[tokio::test]
    async fn a_finished_copied_move_with_a_lost_removal_reply_stays_unconfirmed() {
        let prefix = "drop/";
        let dir = tempfile::tempdir().unwrap();
        let bucket = VersionedBucket(LocalFsBackend::new(dir.path().to_owned()).unwrap());
        write(dir.path(), "drop/Book/01-lost-reply.mp3", b"first");
        write(dir.path(), "drop/Book/02.mp3", b"second");
        write(
            dir.path(),
            "drop/_imported/2026-11-20/Book/01-lost-reply.mp3",
            b"first",
        );
        let settings = IntakeSettings::for_patron(1);
        let listing = observe(&bucket, prefix, &settings).await.unwrap();
        let item = listing.item("Book").unwrap();
        let result = relocate(
            &bucket,
            prefix,
            &listing,
            Some(item),
            "Book",
            "_imported/2026-11-20",
        )
        .await;
        assert!(matches!(result, Cleanup::Unconfirmed { .. }), "{result:?}");
        assert!(!dir.path().join("drop/Book/01-lost-reply.mp3").exists());
        assert!(dir.path().join("drop/Book/02.mp3").exists());
    }

    #[tokio::test]
    async fn readers_compare_equal_only_with_the_same_bytes() {
        let reader = |bytes: &'static [u8]| -> Pin<Box<dyn AsyncRead + Send>> {
            Box::pin(std::io::Cursor::new(bytes))
        };
        assert!(same_bytes(reader(b"abc"), reader(b"abc")).await.unwrap());
        assert!(same_bytes(reader(b""), reader(b"")).await.unwrap());
        assert!(!same_bytes(reader(b"abc"), reader(b"abd")).await.unwrap());
        assert!(!same_bytes(reader(b"abc"), reader(b"abcd")).await.unwrap());
        assert!(!same_bytes(reader(b"abcd"), reader(b"abc")).await.unwrap());
    }

    /// A versioned delete can commit before every response is lost. A fresh
    /// poll must suppress either unchanged remainder, including after restart.
    #[tokio::test]
    async fn an_unconfirmed_first_bucket_removal_does_not_reoffer_the_rest() {
        for policy in [AfterIngest::Delete, AfterIngest::Move] {
            for (first, deleted) in [
                ("Book/01-lost-reply.mp3", true),
                ("Book/01-unconfirmed.mp3", false),
            ] {
                let (store, id) = store_and_folder().await;
                let dir = tempfile::tempdir().unwrap();
                write(dir.path(), first, b"first");
                write(dir.path(), "Book/02.mp3", b"second");
                let backend = VersionedBucket(LocalFsBackend::new(dir.path().to_owned()).unwrap());
                let settings = IntakeSettings {
                    after_ingest: policy,
                    ..IntakeSettings::for_patron(5)
                };
                let drop = folder(&store, &id, &backend, &settings);
                let recorder = Recorder::default();
                run_pass(drop, &|| 0, Some(&recorder)).await.unwrap();
                run_pass(drop, &|| 60_000, Some(&recorder)).await.unwrap();
                finish_item(
                    drop,
                    "Book",
                    &recorder.batch_of("Book"),
                    &IngestOutcome::Added,
                    "2026-11-20",
                )
                .await
                .unwrap();
                assert_eq!(!dir.path().join(first).exists(), deleted);
                let record = load_intake_items(&store, &id)
                    .await
                    .unwrap()
                    .remove("Book")
                    .unwrap();
                assert_eq!(record.tracked.state, TrackedState::Cleanup);
                assert!(record.alternate_signature.is_some());
                assert!(record.error.unwrap().contains("no delete response"));

                // Each pass reads the durable outcome. Neither the original
                // membership nor the same group minus member one is a new job.
                for now in [120_000, 180_000] {
                    assert!(run_pass(drop, &|| now, Some(&recorder))
                        .await
                        .unwrap()
                        .queued
                        .is_empty());
                }
                assert_eq!(recorder.0.lock().unwrap().len(), 1);
                write(dir.path(), "Book/02.mp3", b"a genuinely different upload");
                assert!(run_pass(drop, &|| 240_000, Some(&recorder))
                    .await
                    .unwrap()
                    .queued
                    .is_empty());
                assert_eq!(
                    run_pass(drop, &|| 300_000, Some(&recorder))
                        .await
                        .unwrap()
                        .queued,
                    ["Book"]
                );
                assert_eq!(recorder.0.lock().unwrap().len(), 2);
            }
        }
    }

    #[tokio::test]
    async fn bucket_prune_keeps_replacements_and_objects_without_a_listed_identity() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = "drop/_imported/2026-10-01/";
        let bucket = versioned_bucket(dir.path(), prefix);
        let settings = IntakeSettings {
            prune_imported_days: Some(30),
            ..IntakeSettings::for_patron(1)
        };
        let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 20).unwrap();
        assert_eq!(
            prune_imported(&bucket, "drop/", &settings, today)
                .await
                .unwrap(),
            1
        );
        let day = dir.path().join(prefix);
        assert!(!day.join("stable.m4b").exists());
        assert_eq!(
            std::fs::read(day.join("replaced.m4b")).unwrap(),
            b"replacement"
        );
        assert_eq!(
            std::fs::read(day.join("unidentified.m4b")).unwrap(),
            b"original"
        );
    }

    /// Storage whose plugin declares a version-checked delete and whose
    /// service answers the next ones as queued, then `Unsupported`.
    #[derive(Clone)]
    struct AnswersDeletes(VersionedBucket, Arc<Mutex<Vec<StorageError>>>);

    #[async_trait]
    impl StorageBackend for AnswersDeletes {
        fn name(&self) -> &'static str {
            "answers-deletes"
        }

        fn clone_box(&self) -> Box<dyn StorageBackend> {
            Box::new(self.clone())
        }

        fn capabilities(&self) -> StorageCapabilities {
            self.0.capabilities()
        }

        async fn delete_if_match(&self, key: &str, _: &str) -> StorageResult<()> {
            let queued = self.1.lock().unwrap().pop();
            Err(queued.unwrap_or_else(|| StorageError::Unsupported(key.into())))
        }

        async fn delete(&self, key: &str) -> StorageResult<()> {
            self.0.delete(key).await
        }

        async fn put(&self, key: &str, data: Bytes, meta: ObjectMeta) -> StorageResult<()> {
            self.0.put(key, data, meta).await
        }

        async fn get(&self, key: &str) -> StorageResult<Bytes> {
            self.0.get(key).await
        }

        async fn exists(&self, key: &str) -> StorageResult<bool> {
            self.0.exists(key).await
        }

        async fn probe(&self, key: &str) -> StorageResult<ObjectProbe> {
            self.0.probe(key).await
        }

        async fn copy(&self, from: &str, to: &str) -> StorageResult<()> {
            self.0.copy(from, to).await
        }

        async fn list_page(
            &self,
            prefix: &str,
            cursor: Option<&str>,
            limit: u32,
        ) -> StorageResult<ListPage> {
            self.0.list_page(prefix, cursor, limit).await
        }

        async fn get_stream(
            &self,
            key: &str,
            range: Option<ByteRange>,
        ) -> StorageResult<(ObjectProbe, Pin<Box<dyn AsyncRead + Send>>)> {
            self.0.get_stream(key, range).await
        }

        async fn put_stream(
            &self,
            key: &str,
            body: Pin<Box<dyn AsyncRead + Send>>,
            meta: ObjectMeta,
        ) -> StorageResult<PutStreamResult> {
            self.0.put_stream(key, body, meta).await
        }
    }

    #[tokio::test]
    async fn a_folder_is_cleaned_up_only_where_the_service_checks_the_version() {
        let dir = tempfile::tempdir().unwrap();
        let bucket = versioned_bucket(dir.path(), "drop/");
        let answers = Arc::new(Mutex::new(Vec::new()));
        let mut intake = DeployedIntake {
            id: bookclerk_config::DestinationId::new("drop").unwrap(),
            backend: Arc::new(AnswersDeletes(bucket, Arc::clone(&answers))),
            settings: bookclerk_plugin_host::DestinationSettings::from_granted_config(
                &serde_json::json!({"prefix": "drop/"}),
            ),
        };
        intake.settings.config_revision = 1;
        let stored = IntakeSettings {
            prune_imported_days: Some(7),
            ..IntakeSettings::for_patron(5)
        };
        let mut clock = FolderClock::default();

        // No answer: nothing is decided for good, and it is asked again.
        answers
            .lock()
            .unwrap()
            .push(StorageError::Remote("down".into()));
        let kept = clock.supported_settings(&intake, stored.clone()).await;
        assert_eq!(kept.after_ingest, AfterIngest::Move);
        assert_eq!(clock.deletes_listed_version, None);

        let left = clock.supported_settings(&intake, stored.clone()).await;
        assert_eq!(left.after_ingest, AfterIngest::Leave);
        assert_eq!(left.prune_imported_days, None);

        // The answer is kept until the instance's configuration changes.
        answers
            .lock()
            .unwrap()
            .push(StorageError::NotFound("absent".into()));
        let left = clock.supported_settings(&intake, stored.clone()).await;
        assert_eq!(left.after_ingest, AfterIngest::Leave);
        intake.settings.config_revision = 2;
        let moved = clock.supported_settings(&intake, stored.clone()).await;
        assert_eq!(moved.after_ingest, AfterIngest::Move);
        assert_eq!(moved.prune_imported_days, Some(7));
        assert_eq!(clock.deletes_listed_version, Some((2, true)));
    }

    #[tokio::test]
    async fn a_delete_the_service_cannot_check_leaves_the_file_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let bucket = versioned_bucket(dir.path(), "drop/");
        let settings = IntakeSettings::for_patron(1);
        let listing = observe(&bucket, "drop/", &settings).await.unwrap();
        let backend = AnswersDeletes(bucket, Arc::default());
        let item = listing.item("stable.m4b").unwrap();
        let result = remove(&backend, "drop/", &listing, Some(item)).await;
        assert!(
            matches!(
                result,
                Cleanup::Stopped {
                    moved_any: false,
                    ..
                }
            ),
            "{result:?}"
        );
        assert!(dir.path().join("drop/stable.m4b").exists());
    }

    #[tokio::test]
    async fn bucket_cleanup_keeps_a_replacement_after_the_last_listing() {
        // Even config keys that look local do not identify a platform filesystem.
        let destination = bookclerk_plugin_host::DestinationSettings::from_granted_config(
            &serde_json::json!({"root": "/tmp/drop", "platform_filesystem": true}),
        );
        for (policy, outcome) in [
            (AfterIngest::Move, IngestOutcome::Added),
            (AfterIngest::Delete, IngestOutcome::Added),
            (AfterIngest::Move, IngestOutcome::Failed("bad audio".into())),
        ] {
            let (store, id) = store_and_folder().await;
            let dir = tempfile::tempdir().unwrap();
            let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
            let settings = destination.effective_intake(
                IntakeSettings {
                    after_ingest: policy,
                    prune_imported_days: (policy == AfterIngest::Move).then_some(7),
                    ..IntakeSettings::for_patron(5)
                },
                bookclerk_storage::StorageCapabilities::default(),
            );
            assert_eq!(settings.after_ingest, AfterIngest::Leave);
            assert!(settings.prune_imported_days.is_none());
            let folder = folder(&store, &id, &backend, &settings);
            let recorder = Recorder::default();
            let key = "Book.m4b";
            write(dir.path(), key, b"old");
            run_pass(folder, &|| 0, Some(&recorder)).await.unwrap();
            run_pass(folder, &|| 60_000, Some(&recorder)).await.unwrap();
            let mut listing = observe(&backend, "", &settings).await.unwrap();
            let signature = listing.item(key).unwrap().signature;
            // A backend need not expose an ETag. The completion sees the old
            // listing, while the key already contains the next upload.
            if policy == AfterIngest::Delete {
                listing.etags.clear();
            }
            write(dir.path(), key, b"new upload");
            finish_one(
                folder,
                &listing,
                key,
                &recorder.batch_of(key),
                signature,
                &outcome,
                "2026-11-20",
                0,
            )
            .await
            .unwrap();
            assert_eq!(std::fs::read(dir.path().join(key)).unwrap(), b"new upload");
            assert!(!dir.path().join("_imported").exists());
            assert!(!dir.path().join("_failed").exists());
        }
    }

    #[tokio::test]
    async fn a_settled_item_is_handed_off_once_then_moved() {
        let (store, id) = store_and_folder().await;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "Book A/01.mp3", b"one");
        write(dir.path(), "Book A/02.mp3", b"two");
        write(dir.path(), "Loose.m4b.part", b"partial");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let settings = IntakeSettings::for_patron(5);
        let recorder = Recorder::default();

        let first = run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 0,
            Some(&recorder),
        )
        .await
        .unwrap();
        assert_eq!(first.items, 1, "the partial download is ignored");
        assert!(first.queued.is_empty());

        // Still inside the quiet period.
        let early = run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 59_999,
            Some(&recorder),
        )
        .await
        .unwrap();
        assert!(early.queued.is_empty());

        let ready = run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 60_000,
            Some(&recorder),
        )
        .await
        .unwrap();
        assert_eq!(ready.queued, ["Book A"]);
        let again = run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 120_000,
            Some(&recorder),
        )
        .await
        .unwrap();
        assert!(
            again.queued.is_empty(),
            "a queued item is not handed off twice"
        );
        let submissions = recorder.0.lock().unwrap().clone();
        assert_eq!(submissions.len(), 1);
        assert_eq!(submissions[0].holder, IntakeHolder::Patron(5));
        assert_eq!(submissions[0].members.len(), 2);

        finish_item(
            folder(&store, &id, &backend, &settings),
            "Book A",
            &recorder.batch_of("Book A"),
            &IngestOutcome::Added,
            "2026-11-20",
        )
        .await
        .unwrap();
        assert!(dir
            .path()
            .join("_imported/2026-11-20/Book A/01.mp3")
            .is_file());
        assert!(!dir.path().join("Book A/01.mp3").exists());
        assert!(load_intake_items(&store, &id).await.unwrap().is_empty());

        // The moved item is not seen again.
        let after = run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 200_000,
            Some(&recorder),
        )
        .await
        .unwrap();
        assert_eq!(after.items, 0);
    }

    #[tokio::test]
    async fn a_settled_item_on_a_network_share_is_moved_through_its_copy() {
        let (store, id) = store_and_folder().await;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "Book A/01.mp3", b"one");
        let backend = LocalFsBackend::new(dir.path().to_path_buf())
            .unwrap()
            .with_fs_kind(bookclerk_storage::fs_kind::FsKind::Remote);
        let settings = IntakeSettings::for_patron(5);
        let recorder = Recorder::default();
        for now in [0, 60_000] {
            run_pass(
                folder(&store, &id, &backend, &settings),
                &|| now,
                Some(&recorder),
            )
            .await
            .unwrap();
        }
        finish_item(
            folder(&store, &id, &backend, &settings),
            "Book A",
            &recorder.batch_of("Book A"),
            &IngestOutcome::Added,
            "2026-11-20",
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("_imported/2026-11-20/Book A/01.mp3")).unwrap(),
            b"one"
        );
        assert!(!dir.path().join("Book A/01.mp3").exists());
        assert!(load_intake_items(&store, &id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_share_move_keeps_the_source_when_the_archive_lacks_its_metadata() {
        use bookclerk_storage::StorageBackend as _;
        let (store, id) = store_and_folder().await;
        let dir = tempfile::tempdir().unwrap();
        let backend = LocalFsBackend::new(dir.path().to_path_buf())
            .unwrap()
            .with_fs_kind(bookclerk_storage::fs_kind::FsKind::Remote);
        backend
            .put(
                "Book A/01.mp3",
                bytes::Bytes::from_static(b"one"),
                bookclerk_storage::ObjectMeta {
                    title: Some("Book A".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        // An earlier copy landed the body but not its metadata.
        write(dir.path(), "_imported/2026-11-20/Book A/01.mp3", b"one");
        let settings = IntakeSettings::for_patron(5);
        let recorder = Recorder::default();
        for now in [0, 60_000] {
            run_pass(
                folder(&store, &id, &backend, &settings),
                &|| now,
                Some(&recorder),
            )
            .await
            .unwrap();
        }
        let _ = finish_item(
            folder(&store, &id, &backend, &settings),
            "Book A",
            &recorder.batch_of("Book A"),
            &IngestOutcome::Added,
            "2026-11-20",
        )
        .await;
        assert_eq!(
            backend
                .probe("Book A/01.mp3")
                .await
                .unwrap()
                .meta
                .title
                .as_deref(),
            Some("Book A")
        );
    }

    #[tokio::test]
    async fn a_growing_file_restarts_the_quiet_period() {
        let (store, id) = store_and_folder().await;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "Big.m4b", b"part");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let settings = IntakeSettings::for_patron(1);
        let recorder = Recorder::default();
        run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 0,
            Some(&recorder),
        )
        .await
        .unwrap();
        write(dir.path(), "Big.m4b", b"part and more");
        let grown = run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 60_000,
            Some(&recorder),
        )
        .await
        .unwrap();
        assert!(grown.queued.is_empty());
        let records = load_intake_items(&store, &id).await.unwrap();
        assert_eq!(records["Big.m4b"].tracked.quiet_since_ms, 60_000);
        assert_eq!(records["Big.m4b"].tracked.state, TrackedState::Settling);
    }

    #[tokio::test]
    async fn failures_go_to_failed_with_a_note_and_leave_keeps_the_file() {
        let (store, id) = store_and_folder().await;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "Bad.m4b", b"x");
        write(dir.path(), "Kept.m4b", b"y");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let recorder = Recorder::default();
        let settings = IntakeSettings::for_patron(1);
        run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 0,
            Some(&recorder),
        )
        .await
        .unwrap();
        run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 60_000,
            Some(&recorder),
        )
        .await
        .unwrap();
        let batch = |key: &str| recorder.batch_of(key);
        finish_item(
            folder(&store, &id, &backend, &settings),
            "Bad.m4b",
            &batch("Bad.m4b"),
            &IngestOutcome::Failed("not audio".into()),
            "2026-11-20",
        )
        .await
        .unwrap();
        assert!(dir.path().join("_failed/Bad.m4b").is_file());
        let note = std::fs::read_to_string(dir.path().join("_failed/Bad.m4b.bookclerk-error.txt"))
            .unwrap();
        assert_eq!(note.trim(), "not audio");

        let leave = IntakeSettings {
            after_ingest: AfterIngest::Leave,
            ..settings.clone()
        };
        finish_item(
            folder(&store, &id, &backend, &leave),
            "Kept.m4b",
            &batch("Kept.m4b"),
            &IngestOutcome::Added,
            "2026-11-20",
        )
        .await
        .unwrap();
        assert!(dir.path().join("Kept.m4b").is_file());
        let records = load_intake_items(&store, &id).await.unwrap();
        assert_eq!(records["Kept.m4b"].tracked.state, TrackedState::Done);
        let later = run_pass(
            folder(&store, &id, &backend, &leave),
            &|| 900_000,
            Some(&recorder),
        )
        .await
        .unwrap();
        assert!(later.queued.is_empty(), "a done item is not ingested again");
    }

    #[tokio::test]
    async fn an_unknown_patron_folder_waits() {
        let (store, id) = store_and_folder().await;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "nobody/Book.m4b", b"z");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let settings = IntakeSettings {
            attribute_to: IntakeAttribution::Subfolder,
            patron: None,
            ..IntakeSettings::for_patron(1)
        };
        let recorder = Recorder::default();
        run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 0,
            Some(&recorder),
        )
        .await
        .unwrap();
        let report = run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 60_000,
            Some(&recorder),
        )
        .await
        .unwrap();
        assert_eq!(report.unassigned, ["nobody/Book.m4b"]);
        assert!(recorder.0.lock().unwrap().is_empty());
    }
    #[tokio::test]
    async fn old_imported_days_are_pruned_and_other_files_kept() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "_imported/2026-10-01/Old/01.mp3", b"old");
        write(dir.path(), "_imported/2026-11-19/New/01.mp3", b"new");
        write(dir.path(), "_imported/notes/keep.txt", b"mine");
        write(dir.path(), "_imported/2026-1-01/odd.txt", b"not ours");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 20).unwrap();
        let off = IntakeSettings::for_patron(1);
        assert_eq!(prune_imported(&backend, "", &off, today).await.unwrap(), 0);
        let on = IntakeSettings {
            prune_imported_days: Some(30),
            ..IntakeSettings::for_patron(1)
        };
        assert_eq!(prune_imported(&backend, "", &on, today).await.unwrap(), 1);
        assert!(!dir.path().join("_imported/2026-10-01/Old/01.mp3").exists());
        assert!(dir.path().join("_imported/2026-11-19/New/01.mp3").is_file());
        assert!(dir.path().join("_imported/notes/keep.txt").is_file());
        assert!(dir.path().join("_imported/2026-1-01/odd.txt").is_file());
    }
    fn member(path: &str, outcome: MemberOutcome, reason: Option<&str>) -> IngestMember {
        IngestMember {
            member_no: 0,
            parent_no: None,
            path: path.to_string(),
            size: 1,
            sha256: None,
            received: 1,
            storage_key: None,
            signature: None,
            outcome,
            reason: reason.map(str::to_string),
            edition_id: None,
        }
    }

    #[test]
    fn a_batch_outcome_decides_imported_or_failed() {
        let stored = member("Dune/01.mp3", MemberOutcome::Matched, None);
        let extra = member(
            "Dune/notes.exe",
            MemberOutcome::Refused,
            Some("unsupported"),
        );
        let broken = member(
            "Dune/02.mp3",
            MemberOutcome::Failed,
            Some("intake_unavailable"),
        );
        assert_eq!(
            outcome_of(IngestState::Running, std::slice::from_ref(&stored)),
            None
        );
        assert_eq!(
            outcome_of(IngestState::Done, &[stored.clone(), extra.clone()]),
            Some(IngestOutcome::Added),
            "a refused extra does not fail the book"
        );
        assert_eq!(
            outcome_of(IngestState::Done, &[stored.clone(), broken]),
            Some(IngestOutcome::Failed(
                "Dune/02.mp3: intake_unavailable".to_string()
            ))
        );
        assert_eq!(
            outcome_of(IngestState::Done, &[extra]),
            Some(IngestOutcome::Failed(
                "Dune/notes.exe: unsupported".to_string()
            ))
        );
        assert_eq!(
            outcome_of(IngestState::Cancelled, &[stored]),
            Some(IngestOutcome::Failed(
                "the ingest batch was cancelled".to_string()
            ))
        );
        assert_eq!(
            outcome_of(IngestState::Done, &[]),
            Some(IngestOutcome::Failed(
                "nothing in the item could be stored".to_string()
            ))
        );
    }

    /// Refuses every submission.
    struct Refuser;

    #[async_trait]
    impl IngestHandOff for Refuser {
        async fn submit(&self, _: IntakeSubmission) -> Result<(), HandOffError> {
            Err(HandOffError::Refused("the holder is not active".into()))
        }
    }

    #[tokio::test]
    async fn a_refused_item_goes_to_failed_with_the_reason() {
        let (store, id) = store_and_folder().await;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "Book.m4b", b"book");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let settings = IntakeSettings::for_patron(5);
        run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 0,
            Some(&Refuser),
        )
        .await
        .unwrap();
        let report = run_pass(
            folder(&store, &id, &backend, &settings),
            &|| 60_000,
            Some(&Refuser),
        )
        .await
        .unwrap();
        assert_eq!(report.refused, ["Book.m4b"]);
        assert!(dir.path().join("_failed/Book.m4b").is_file());
        let note = std::fs::read_to_string(dir.path().join("_failed/Book.m4b.bookclerk-error.txt"))
            .unwrap();
        assert_eq!(note, "the holder is not active\n");
    }

    #[test]
    fn day_folders_are_utc_dates() {
        assert_eq!(day_of(1_795_132_800_000), "2026-11-20");
    }

    /// Never queues anything.
    struct Unavailable;

    #[async_trait]
    impl IngestHandOff for Unavailable {
        async fn submit(&self, _: IntakeSubmission) -> Result<(), HandOffError> {
            Err(HandOffError::Unavailable(anyhow::anyhow!("queue full")))
        }
    }

    #[tokio::test]
    async fn an_item_whose_batch_never_ran_settles_again_untouched() {
        let (store, id) = store_and_folder().await;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "Book.m4b", b"book");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let settings = IntakeSettings::for_patron(5);
        let drop = folder(&store, &id, &backend, &settings);
        run_pass(drop, &|| 0, Some(&Unavailable)).await.unwrap();
        let report = run_pass(drop, &|| 60_000, Some(&Unavailable))
            .await
            .unwrap();
        assert!(report.queued.is_empty());
        // The record names a batch that was never written.
        let record = load_intake_items(&store, &id).await.unwrap()["Book.m4b"].clone();
        assert_eq!(record.tracked.state, TrackedState::Queued);
        let first_batch = record.batch_id.unwrap();
        assert_eq!(finish_ended(drop, 70_000).await.unwrap(), 1);
        let record = load_intake_items(&store, &id).await.unwrap()["Book.m4b"].clone();
        assert_eq!(record.tracked.state, TrackedState::Settling);
        assert_eq!(record.tracked.quiet_since_ms, 70_000);
        assert!(dir.path().join("Book.m4b").is_file(), "the file stays");
        // It is handed off again, under a new batch id, once quiet.
        let recorder = Recorder::default();
        let again = run_pass(drop, &|| 130_000, Some(&recorder)).await.unwrap();
        assert_eq!(again.queued, ["Book.m4b"]);
        assert_ne!(recorder.batch_of("Book.m4b"), first_batch);
    }

    /// Creates the open batch, as the queue does, then fails to queue it.
    struct OpensThenFails<'a>(&'a LibraryStore, i64);

    #[async_trait]
    impl IngestHandOff for OpensThenFails<'_> {
        async fn submit(&self, submission: IntakeSubmission) -> Result<(), HandOffError> {
            let specs: Vec<MemberSpec> = submission
                .members
                .iter()
                .map(|member| MemberSpec {
                    path: bookclerk_archive::EntryPath::admit(&member.path).unwrap(),
                    size: member.size,
                    sha256: None,
                    intake: Some(IntakeRef {
                        key: member.key.clone(),
                        signature: Some(member.signature.clone()),
                    }),
                })
                .collect();
            bookclerk_control_plane::create_intake_batch(
                self.0,
                &submission.batch_id,
                self.1,
                "node-a",
                &submission.plugin_instance_id,
                &specs,
            )
            .await
            .unwrap()
            .unwrap();
            Err(HandOffError::Unavailable(anyhow::anyhow!("queue full")))
        }
    }

    #[tokio::test]
    async fn a_batch_cancelled_before_the_item_was_released_settles_again() {
        let (store, id) = store_and_folder().await;
        let patron = store
            .create_user(bookclerk_library::UserRole::Member, Some("Pat"), None)
            .await
            .unwrap()
            .id;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "Book.m4b", b"book");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let settings = IntakeSettings::for_patron(patron);
        let drop = folder(&store, &id, &backend, &settings);
        let opens = OpensThenFails(&store, patron);
        run_pass(drop, &|| 0, Some(&opens)).await.unwrap();
        run_pass(drop, &|| 60_000, Some(&opens)).await.unwrap();
        let record = load_intake_items(&store, &id).await.unwrap()["Book.m4b"].clone();
        let batch = IngestBatchId::parse(record.batch_id.as_deref().unwrap()).unwrap();
        // The runner cancelled the open batch, then stopped before it
        // released the item.
        assert!(cancel_batch(&store, &batch).await.unwrap());
        assert_eq!(finish_ended(drop, 70_000).await.unwrap(), 1);
        let record = load_intake_items(&store, &id).await.unwrap()["Book.m4b"].clone();
        assert_eq!(record.tracked.state, TrackedState::Settling);
        assert_eq!(record.batch_id, None);
        assert!(dir.path().join("Book.m4b").is_file(), "the file stays");
        assert!(!dir.path().join("_failed").exists(), "nothing was failed");
    }

    /// Creates each batch and runs it to a failure at once.
    struct EndsAsFailed<'a>(OpensThenFails<'a>);

    #[async_trait]
    impl IngestHandOff for EndsAsFailed<'_> {
        async fn submit(&self, submission: IntakeSubmission) -> Result<(), HandOffError> {
            let id = submission.batch_id.clone();
            let _ = self.0.submit(submission).await;
            let store = self.0 .0;
            assert!(bookclerk_control_plane::mark_committed(store, &id, "job-1")
                .await
                .unwrap());
            assert!(bookclerk_control_plane::start_batch(store, &id, "job-1")
                .await
                .unwrap());
            bookclerk_control_plane::finish_batch(store, &id, IngestState::Failed, Some("broken"))
                .await
                .unwrap();
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_failed_listing_is_not_repeated_for_each_ended_item() {
        let (store, id) = store_and_folder().await;
        let patron = store
            .create_user(bookclerk_library::UserRole::Member, Some("Pat"), None)
            .await
            .unwrap()
            .id;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "Book.m4b", b"book");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let settings = IntakeSettings::for_patron(patron);
        let drop = folder(&store, &id, &backend, &settings);
        let ends = EndsAsFailed(OpensThenFails(&store, patron));
        run_pass(drop, &|| 0, Some(&ends)).await.unwrap();
        assert_eq!(
            run_pass(drop, &|| 60_000, Some(&ends))
                .await
                .unwrap()
                .queued,
            ["Book.m4b"]
        );
        let record = load_intake_items(&store, &id).await.unwrap()["Book.m4b"].clone();
        let batch_id = record.batch_id.clone().unwrap();
        // An earlier item's listing failed in this call: this one waits
        // instead of listing the folder again.
        let mut listing = ListingCache::Failed("earlier page broke".into());
        let err = finish_queued(drop, &record, &batch_id, &mut listing, 70_000, "2026-11-20")
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("earlier page broke"), "{err:#}");
        assert!(dir.path().join("Book.m4b").is_file(), "nothing moved");
        let record = load_intake_items(&store, &id).await.unwrap()["Book.m4b"].clone();
        assert_eq!(record.tracked.state, TrackedState::Queued);
        // The next call lists the folder and fails the item.
        assert_eq!(finish_ended(drop, 70_000).await.unwrap(), 1);
        assert!(dir.path().join("_failed/Book.m4b").is_file());
    }

    #[tokio::test]
    async fn the_next_listing_waits_only_for_deadlines_the_pass_did_not_judge() {
        let (store, id) = store_and_folder().await;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "Book.m4b", b"book");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let settings = IntakeSettings::for_patron(5);
        let drop = folder(&store, &id, &backend, &settings);
        let report = run_pass(drop, &|| 1_000, None).await.unwrap();
        assert_eq!(report.evaluated_ms, 1_000);
        // The item's deadline, 61 s, passes while the runner is still busy
        // (say at 70 s); it was not judged, so it still starts a listing.
        assert_eq!(
            next_ready(&store, &id, &settings, report.evaluated_ms).await,
            61_000
        );
    }

    #[tokio::test]
    async fn a_partial_move_keeps_the_rest_from_being_ingested_again() {
        let (store, id) = store_and_folder().await;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "Book/01.mp3", b"one");
        write(dir.path(), "Book/02.mp3", b"two");
        // Someone else's file already sits where track 02 would go.
        write(dir.path(), "_imported/2026-11-20/Book/02.mp3", b"theirs");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let settings = IntakeSettings::for_patron(5);
        let drop = folder(&store, &id, &backend, &settings);
        let recorder = Recorder::default();
        run_pass(drop, &|| 0, Some(&recorder)).await.unwrap();
        run_pass(drop, &|| 60_000, Some(&recorder)).await.unwrap();
        finish_item(
            drop,
            "Book",
            &recorder.batch_of("Book"),
            &IngestOutcome::Added,
            "2026-11-20",
        )
        .await
        .unwrap();
        assert!(dir
            .path()
            .join("_imported/2026-11-20/Book/01.mp3")
            .is_file());
        assert!(dir.path().join("Book/02.mp3").is_file());
        assert_eq!(
            std::fs::read(dir.path().join("_imported/2026-11-20/Book/02.mp3")).unwrap(),
            b"theirs"
        );
        let record = load_intake_items(&store, &id).await.unwrap()["Book"].clone();
        assert_eq!(record.tracked.state, TrackedState::Cleanup);
        assert!(record.error.unwrap().contains("Book/02.mp3"));
        let plan = record.cleanup.unwrap();
        assert_eq!(plan.attempts, 1);
        // The track left behind is not handed off on its own.
        let later = run_pass(drop, &|| 900_000, Some(&recorder)).await.unwrap();
        assert!(later.queued.is_empty());
        assert_eq!(recorder.0.lock().unwrap().len(), 1);

        // Before its backoff ends nothing is tried; once it ends, and the
        // way is clear, the rest is moved and the record dropped.
        std::fs::remove_file(dir.path().join("_imported/2026-11-20/Book/02.mp3")).unwrap();
        assert_eq!(
            finish_ended(drop, plan.next_attempt_ms - 1).await.unwrap(),
            0
        );
        assert!(dir.path().join("Book/02.mp3").is_file());
        assert_eq!(finish_ended(drop, plan.next_attempt_ms).await.unwrap(), 1);
        assert_eq!(
            std::fs::read(dir.path().join("_imported/2026-11-20/Book/02.mp3")).unwrap(),
            b"two"
        );
        assert!(!dir.path().join("Book").exists() || !dir.path().join("Book/02.mp3").exists());
        assert!(load_intake_items(&store, &id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_cleanup_that_stopped_before_its_result_was_stored_is_resumed() {
        let (store, id) = store_and_folder().await;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "Book/01.mp3", b"one");
        write(dir.path(), "Book/02.mp3", b"two");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let settings = IntakeSettings::for_patron(5);
        let drop = folder(&store, &id, &backend, &settings);
        let recorder = Recorder::default();
        run_pass(drop, &|| 0, Some(&recorder)).await.unwrap();
        run_pass(drop, &|| 60_000, Some(&recorder)).await.unwrap();
        let batch = recorder.batch_of("Book");
        // The plan was stored, then the runner stopped after moving track 01.
        let plan = CleanupPlan::new(
            CleanupOutcome::Added,
            CleanupAction::Move {
                target: "_imported/2026-11-20".into(),
            },
        );
        assert!(finish_intake_item(
            &store,
            &id,
            "Book",
            &batch,
            &IntakeFinish::BeginCleanup(plan)
        )
        .await
        .unwrap());
        // As the runner does, it recorded what is left before and after
        // track 01, then stopped once that move was done.
        let mut listing = ListingCache::NotYet;
        let listed = listing.get(drop).await.unwrap();
        let members = &listed.item("Book").unwrap().members;
        let progress = IntakeFinish::CleanupProgress {
            remaining: signature_of(members, None),
            next: signature_of(members.get(1..).unwrap(), None),
        };
        assert!(finish_intake_item(&store, &id, "Book", &batch, &progress)
            .await
            .unwrap());
        write(dir.path(), "_imported/2026-11-20/Book/01.mp3", b"one");
        std::fs::remove_file(dir.path().join("Book/01.mp3")).unwrap();
        // Track 02 alone does not settle as a new item…
        for now in [900_000, 1_000_000] {
            let later = run_pass(drop, &|| now, Some(&recorder)).await.unwrap();
            assert!(later.queued.is_empty());
        }
        assert_eq!(recorder.0.lock().unwrap().len(), 1);
        // …and the next finishing pass moves it after the rest.
        assert_eq!(finish_ended(drop, 1_100_000).await.unwrap(), 1);
        assert_eq!(
            std::fs::read(dir.path().join("_imported/2026-11-20/Book/02.mp3")).unwrap(),
            b"two"
        );
        assert!(load_intake_items(&store, &id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failure_note_never_replaces_a_file() {
        let (store, id) = store_and_folder().await;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "Bad.m4b", b"x");
        write(dir.path(), "_failed/Bad.m4b.bookclerk-error.txt", b"mine");
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        let settings = IntakeSettings::for_patron(5);
        let drop = folder(&store, &id, &backend, &settings);
        run_pass(drop, &|| 0, Some(&Refuser)).await.unwrap();
        let report = run_pass(drop, &|| 60_000, Some(&Refuser)).await.unwrap();
        assert_eq!(report.refused, ["Bad.m4b"]);
        assert_eq!(
            std::fs::read(dir.path().join("_failed/Bad.m4b.bookclerk-error.txt")).unwrap(),
            b"mine"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("_failed/Bad.m4b.bookclerk-error-2.txt"))
                .unwrap(),
            "the holder is not active\n"
        );
    }

    #[test]
    fn a_repeated_listing_cursor_fails_the_listing() {
        let mut seen = BTreeSet::new();
        assert_eq!(
            next_cursor(&mut seen, Some("A".into())).unwrap().as_deref(),
            Some("A")
        );
        assert_eq!(
            next_cursor(&mut seen, Some("B".into())).unwrap().as_deref(),
            Some("B")
        );
        assert!(next_cursor(&mut seen, Some("A".into())).is_err());
        assert_eq!(next_cursor(&mut seen, None).unwrap(), None);
    }

    #[tokio::test]
    async fn a_past_deadline_does_not_start_a_listing_every_tick() {
        let (store, id) = store_and_folder().await;
        let settings = IntakeSettings::for_patron(5);
        let settling = |quiet_since_ms| bookclerk_intake::TrackedItem {
            state: TrackedState::Settling,
            signature: bookclerk_intake::ItemSignature::from_hex(&"ab".repeat(32)).unwrap(),
            quiet_since_ms,
        };
        apply_intake_writes(
            &store,
            &id,
            &[
                IntakeWrite::Store {
                    item_key: "waiting for a patron".into(),
                    tracked: settling(0),
                },
                IntakeWrite::Store {
                    item_key: "still copying".into(),
                    tracked: settling(100_000),
                },
            ],
        )
        .await
        .unwrap();
        assert_eq!(next_ready(&store, &id, &settings, 120_000).await, 160_000);
        assert_eq!(next_ready(&store, &id, &settings, 170_000).await, 0);
    }
}
