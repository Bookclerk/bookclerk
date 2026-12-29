//! The `ingest_batch` job: turns a committed batch's staged files into
//! patron-held editions in the library's storage.
//!
//! The job runs on the node that holds the batch's bytes. It checks each
//! member against its manifest, expands archives in the confined media
//! worker, groups the files into books ([`super::identify::group`]),
//! resolves each book through an import listing held by the uploader, and
//! writes the files to every deployed destination under the edition's
//! naming. Each member ends with an outcome the uploader can read back;
//! nothing is retried member by member.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail};
use bookclerk_acquire::{storage_key_with_contexts, NamingContext};
use bookclerk_archive::{ArchiveFormat, EntryPath, Limits, RefusalReason, StopReason, SNIFF_BYTES};
use bookclerk_config::Config;
use bookclerk_control_plane::{
    add_expanded_members, batch_members, finish_batch, load_batch, load_or_create_node_identity,
    patron_holding_id, record_ingest_acquired, set_member_outcomes, settle_expansion, staged_bytes,
    start_batch, ExpandedEntry, IngestBatch, IngestBatchId, IngestMember, IngestSource,
    IngestState, MemberOutcome, OutcomeUpdate, StagingQuota,
};
use bookclerk_library::{
    call_number, copy_source_id, AcquireStatus, AcquireWriter, AudioStream, FileOwner, FileProbe,
    FileRole, JobPayload, JobTrigger, LibraryStore, PlayingPosition, RecordedFile,
};
use bookclerk_resolve::{Entitlement, Holder, HoldingDraft, LinkReason, Listing, Reporter};
use bookclerk_storage::{ByteRange, ObjectMeta};
use chrono::Utc;
use serde::Serialize;
use tracing::warn;

use super::identify::{self, BookGroup, BookKey, Candidate, FileKind};
use super::intake_copy::{self, CopyFailure};
use super::staging;
use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::AdmitJob;
use crate::node_api::uploads::{owner_destinations, OwnerDestination};
use bookclerk_acquire::file_evidence::{
    check_evidence, default_language, embedded_cover_print, facts_of, file_chapter_claims,
    file_chapters, stream_chapters, Expected, FilePart,
};

/// What one run did, as the job's result text.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IngestSummary {
    /// Books stored under an edition a strong identifier named.
    pub matched: u32,
    /// Books stored under a new local edition for an Administrator to
    /// review.
    pub needs_review: u32,
    /// Books the library already had.
    pub duplicate: u32,
    /// Files refused (type, digest, archive entry rules).
    pub refused: u32,
    /// Files that could not be stored.
    pub failed: u32,
    /// Archives expanded.
    pub expanded: u32,
}

impl IngestSummary {
    /// Counts `updates` into the summary.
    fn count(&mut self, updates: &[OutcomeUpdate]) {
        for update in updates {
            match update.outcome {
                MemberOutcome::Matched => self.matched += 1,
                MemberOutcome::NeedsReview => self.needs_review += 1,
                MemberOutcome::Duplicate => self.duplicate += 1,
                MemberOutcome::Refused => self.refused += 1,
                MemberOutcome::Failed => self.failed += 1,
                MemberOutcome::Expanded => self.expanded += 1,
                MemberOutcome::Pending => {}
            }
        }
    }
}

/// An outcome for `member_no` with no edition.
fn outcome(member_no: u32, outcome: MemberOutcome, reason: &str) -> OutcomeUpdate {
    OutcomeUpdate {
        member_no,
        outcome,
        reason: Some(reason.to_string()),
        edition_id: None,
    }
}

/// The outcomes [`settle_expansion`] records when `archive` does not fit:
/// the archive and its entries waiting to be stored, numbered from `first`,
/// fail together.
fn unsettled(archive: u32, first: u32, entries: &[ExpandedEntry]) -> Vec<OutcomeUpdate> {
    let waiting = (first..)
        .zip(entries)
        .filter(|(_, entry)| entry.outcome == MemberOutcome::Pending)
        .map(|(member_no, _)| member_no);
    std::iter::once(archive)
        .chain(waiting)
        .map(|member_no| {
            outcome(
                member_no,
                MemberOutcome::Failed,
                stop_code(StopReason::TotalExceeded),
            )
        })
        .collect()
}

/// Runs the `ingest_batch` job named by `payload`.
///
/// # Returns
///
/// The run's [`IngestSummary`] as JSON.
///
/// # Errors
///
/// Returns an error when the batch is missing, staged on another node or
/// not committed, when the library cannot be read or written, or when the
/// job is cancelled. The batch is marked failed (or cancelled) first.
#[doc(hidden)]
pub async fn run_ingest_batch(
    state: &AppState,
    payload: &JobPayload,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let raw = payload
        .ingest_batch
        .as_deref()
        .ok_or_else(|| anyhow!("ingest_batch job without a batch"))?;
    let id = IngestBatchId::parse(raw).ok_or_else(|| anyhow!("malformed ingest batch id"))?;
    let library = state.library_snapshot().await;
    let cfg = state.config.read().await.clone();
    let files_dir = cfg.paths().files_dir.clone();
    let node_id = load_or_create_node_identity(&files_dir)?.node_id;
    let batch = load_batch(&library, &id)
        .await?
        .ok_or_else(|| anyhow!("ingest batch {id} is gone"))?;
    if batch.node_id != node_id {
        bail!("ingest batch {id} is staged on another node");
    }
    let job_id = ctx
        .map(|ctx| ctx.fence.job_id.clone())
        .or_else(|| batch.job_id.clone())
        .unwrap_or_default();
    if !start_batch(&library, &id, &job_id).await? {
        bail!("ingest batch {id} is not committed");
    }
    let run = Run {
        state,
        library: &library,
        cfg: &cfg,
        files_dir: &files_dir,
        batch: &batch,
        ctx,
    };
    let result = run.ingest().await;
    let (final_state, detail) = match &result {
        Ok(_) => (IngestState::Done, None),
        Err(_) if ctx.is_some_and(JobExecCtx::is_cancelled) => {
            (IngestState::Cancelled, Some("cancelled".to_string()))
        }
        Err(err) => (IngestState::Failed, Some(err.to_string())),
    };
    finish_batch(&library, &id, final_state, detail.as_deref()).await?;
    if let Err(err) = staging::remove_batch(&files_dir, &id).await {
        warn!(batch = %id, error = %err, "could not remove a finished batch's staged files");
    }
    // Whatever the run stored is matched, also when it failed or was
    // cancelled partway.
    crate::edition_match::queue_batch_match(state, &library, &id).await;
    let summary = result?;
    Ok(serde_json::to_string(&summary)?)
}

/// One run of the job over one batch.
struct Run<'a> {
    /// Daemon state (destinations, media).
    state: &'a AppState,
    /// The library the batch lives in.
    library: &'a LibraryStore,
    /// The configuration the run started with.
    cfg: &'a Config,
    /// `$BOOKCLERK_FILES_DIR`.
    files_dir: &'a Path,
    /// The batch.
    batch: &'a IngestBatch,
    /// The job's context, for cancellation.
    ctx: Option<&'a JobExecCtx>,
}

impl Run<'_> {
    /// Whose word the files' names and tags are: this library's when an Owner
    /// or Administrator uploaded them, otherwise only the patron's, which
    /// never changes a title the library vouches for.
    async fn reporter(&self) -> anyhow::Result<Reporter> {
        let uploader = self.library.get_user(self.batch.user_id).await?;
        Ok(if uploader.is_some_and(|user| user.role.is_privileged()) {
            Reporter::Library
        } else {
            Reporter::Outside
        })
    }

    /// Fails when the job was cancelled.
    fn check_cancelled(&self) -> anyhow::Result<()> {
        if self.ctx.is_some_and(JobExecCtx::is_cancelled) {
            bail!("cancelled");
        }
        Ok(())
    }

    /// Records `updates` and counts them into `summary`.
    async fn record(
        &self,
        summary: &mut IngestSummary,
        updates: &[OutcomeUpdate],
    ) -> anyhow::Result<()> {
        if updates.is_empty() {
            return Ok(());
        }
        set_member_outcomes(self.library, &self.batch.id, updates).await?;
        summary.count(updates);
        Ok(())
    }

    /// The staged file of `member_no`.
    fn staged(&self, member_no: u32) -> PathBuf {
        staging::member_file(self.files_dir, &self.batch.id, member_no)
    }

    /// Runs every stage over the batch.
    async fn ingest(&self) -> anyhow::Result<IngestSummary> {
        let mut summary = IngestSummary::default();
        let members = batch_members(self.library, &self.batch.id).await?;
        let mut updates = Vec::new();
        let mut ready = Vec::new();
        let mut lost = BTreeSet::new();
        for member in members
            .into_iter()
            .filter(|member| member.outcome == MemberOutcome::Pending && member.parent_no.is_none())
        {
            self.check_cancelled()?;
            match self.check_member(&member).await {
                Ok(()) => ready.push(member),
                Err(update) => {
                    updates.push(update);
                    lost.extend(lost_book(&member.path));
                }
            }
        }
        self.record(&mut summary, &updates).await?;
        let candidates = self.expand_archives(&mut summary, ready, &mut lost).await?;
        let candidates = self.refuse_silent(&mut summary, candidates).await?;
        let (groups, refusals) = identify::group(&candidates, &lost);
        let updates: Vec<_> = refusals
            .iter()
            .map(|refusal| outcome(refusal.member_no, MemberOutcome::Refused, refusal.reason))
            .collect();
        self.record(&mut summary, &updates).await?;
        let destinations = match owner_destinations(self.state).await {
            Ok(destinations) if !destinations.is_empty() => destinations,
            Ok(_) | Err(_) => {
                let updates: Vec<_> = groups
                    .iter()
                    .flat_map(group_members)
                    .map(|member_no| outcome(member_no, MemberOutcome::Failed, "no_destination"))
                    .collect();
                self.record(&mut summary, &updates).await?;
                return Ok(summary);
            }
        };
        for group in &groups {
            self.check_cancelled()?;
            let updates = self.store_book(group, &destinations).await?;
            self.record(&mut summary, &updates).await?;
        }
        Ok(summary)
    }

    /// Brings `member`'s bytes into staging (an intake member) and checks
    /// them against the manifest.
    ///
    /// # Errors
    ///
    /// The member's refusal or failure.
    async fn check_member(&self, member: &IngestMember) -> Result<(), OutcomeUpdate> {
        let path = self.staged(member.member_no);
        if self.batch.source == IngestSource::Intake {
            self.copy_intake(member, &path).await?;
        }
        let len = tokio::fs::metadata(&path).await.map(|meta| meta.len());
        if len.ok() != Some(member.size) {
            return Err(outcome(
                member.member_no,
                MemberOutcome::Failed,
                "missing_bytes",
            ));
        }
        if let Some(expected) = &member.sha256 {
            match staging::sha256_file(&path).await {
                Ok(actual) if actual == *expected => {}
                Ok(_) => {
                    return Err(outcome(
                        member.member_no,
                        MemberOutcome::Refused,
                        "digest_mismatch",
                    ))
                }
                Err(_) => {
                    return Err(outcome(
                        member.member_no,
                        MemberOutcome::Failed,
                        "unreadable",
                    ))
                }
            }
        }
        Ok(())
    }

    /// Copies an intake member from its drop folder (deployed on this node,
    /// by instance id) into staging.
    ///
    /// # Errors
    ///
    /// `intake_unavailable` when the drop folder is not deployed here or the
    /// object cannot be read; `intake_changed` when the object no longer
    /// has the size it settled with (it is still being written). A read
    /// that breaks partway resumes from the staged length, a few times with
    /// backoff, before the member fails.
    async fn copy_intake(&self, member: &IngestMember, path: &Path) -> Result<(), OutcomeUpdate> {
        let unavailable = || {
            outcome(
                member.member_no,
                MemberOutcome::Failed,
                "intake_unavailable",
            )
        };
        let (Some(instance), Some(key)) = (
            self.batch.intake_instance.as_deref(),
            member.storage_key.as_deref(),
        ) else {
            return Err(unavailable());
        };
        let Some(source) = intake_source(self.state, instance).await else {
            return Err(unavailable());
        };
        // The copy caps each body itself; a range never reaches past the
        // end, which backends refuse.
        let open = |offset: u64, _length: u64| {
            let source = Arc::clone(&source);
            async move {
                let range = (offset > 0).then_some(ByteRange {
                    offset,
                    length: None,
                });
                // The version a resumed read must match: the backend's
                // version id, else its ETag, else its change signature.
                source
                    .get_stream(key, range)
                    .await
                    .map(|(probe, body)| {
                        let identity = probe
                            .version_id
                            .or(probe.etag)
                            .or(probe.signature)
                            .filter(|identity| !identity.is_empty());
                        (identity, body)
                    })
                    .map_err(std::io::Error::other)
            }
        };
        match intake_copy::copy_resumable(open, path, member.size, INTAKE_COPY_BACKOFF).await {
            Ok(()) => Ok(()),
            Err(CopyFailure::Unavailable) => Err(unavailable()),
            Err(CopyFailure::Changed) => Err(outcome(
                member.member_no,
                MemberOutcome::Failed,
                "intake_changed",
            )),
        }
    }

    /// Expands the archives among `ready` and returns every file left to
    /// group: the plain members and the archives' entries. The books of the
    /// audio that could not be expanded are added to `lost`.
    async fn expand_archives(
        &self,
        summary: &mut IngestSummary,
        ready: Vec<IngestMember>,
        lost: &mut BTreeSet<BookKey>,
    ) -> anyhow::Result<Vec<Candidate>> {
        let mut candidates = Vec::new();
        for member in ready {
            self.check_cancelled()?;
            let path = self.staged(member.member_no);
            let head = staging::head(&path, SNIFF_BYTES).await.unwrap_or_default();
            if ArchiveFormat::sniff(&head).is_none() {
                if ArchiveFormat::looks_like_archive(&head) {
                    let refused = outcome(
                        member.member_no,
                        MemberOutcome::Refused,
                        "unsupported_archive",
                    );
                    self.record(summary, &[refused]).await?;
                    lost.extend(lost_book(&member.path));
                } else {
                    candidates.push(Candidate {
                        member_no: member.member_no,
                        path: member.path,
                    });
                }
                continue;
            }
            match self.expand(&member, &path, lost).await? {
                Ok(children) => {
                    summary.expanded += 1;
                    candidates.extend(children);
                }
                Err(failed) => {
                    self.record(summary, &failed).await?;
                    lost.extend(lost_book(&member.path));
                }
            }
        }
        Ok(candidates)
    }

    /// Refuses the files of `candidates` that are named like audio but hold
    /// none (a trailer beside the chapters), so no book gets a part that
    /// cannot play, and returns the rest. A file the tag reader cannot read
    /// stays: nothing says it is silent.
    async fn refuse_silent(
        &self,
        summary: &mut IngestSummary,
        candidates: Vec<Candidate>,
    ) -> anyhow::Result<Vec<Candidate>> {
        let mut kept = Vec::with_capacity(candidates.len());
        let mut refused = Vec::new();
        for candidate in candidates {
            self.check_cancelled()?;
            let silent = FileKind::of(&candidate.path) == FileKind::Audio
                && bookclerk_media::pool()
                    .is_without_audio(&self.staged(candidate.member_no))
                    .await;
            // A cancel during the last probe is still a cancel.
            self.check_cancelled()?;
            if silent {
                refused.push(outcome(
                    candidate.member_no,
                    MemberOutcome::Refused,
                    "no_audio",
                ));
            } else {
                kept.push(candidate);
            }
        }
        self.record(summary, &refused).await?;
        Ok(kept)
    }

    /// Expands archive `member` in the media worker, records its entries
    /// as new members and moves their bytes into staging. The books of
    /// refused audio entries are added to `lost`.
    ///
    /// # Returns
    ///
    /// The written entries to group, or the failure of the archive and of
    /// any entry already recorded.
    async fn expand(
        &self,
        member: &IngestMember,
        path: &Path,
        lost: &mut BTreeSet<BookKey>,
    ) -> anyhow::Result<Result<Vec<Candidate>, Vec<OutcomeUpdate>>> {
        let uploads = &self.cfg.uploads;
        // One archive at a time, so two never spend the same room.
        let _turn = turn_of(&EXPANDING, || self.check_cancelled()).await?;
        self.check_cancelled()?;
        let disk_full = || {
            vec![outcome(
                member.member_no,
                MemberOutcome::Failed,
                "disk_full",
            )]
        };
        let floor = uploads.free_disk_floor();
        let room = staging::above_floor(self.files_dir, floor);
        let Some(disk) = staging::room_for(room, member.size, floor) else {
            return Ok(Err(disk_full()));
        };
        // What the drop folder holds is the operator's, not a person's quota.
        let staged = match self.batch.source {
            IngestSource::Upload => staged_bytes(self.library, self.batch.user_id).await?,
            IngestSource::Intake => 0,
        };
        let quota = quota_for_expansion(uploads.max_staged_bytes, staged, member.size);
        let limits = Limits {
            max_entry_bytes: Limits::UPLOAD_DEFAULTS
                .max_entry_bytes
                .min(uploads.max_file_bytes),
            ..Limits::UPLOAD_DEFAULTS.with_total_at_most(quota.min(disk))
        };
        let out = staging::extract_dir(self.files_dir, &self.batch.id, member.member_no);
        let report = match bookclerk_media::extract_archive(path, &out, limits).await {
            Ok(report) => report,
            Err(err) => {
                warn!(batch = %self.batch.id, member = member.member_no, error = %err, "archive expansion failed");
                let _ = tokio::fs::remove_dir_all(&out).await;
                let reason = if matches!(err, bookclerk_media::MediaError::NotIsolated { .. }) {
                    "media_worker_unavailable"
                } else {
                    "archive_unreadable"
                };
                return Ok(Err(vec![outcome(
                    member.member_no,
                    MemberOutcome::Failed,
                    reason,
                )]));
            }
        };
        if let Some(stop) = report.stopped {
            let _ = tokio::fs::remove_dir_all(&out).await;
            if stop == StopReason::TotalExceeded && limits.max_total_bytes == disk {
                return Ok(Err(disk_full()));
            }
            return Ok(Err(vec![outcome(
                member.member_no,
                MemberOutcome::Failed,
                stop_code(stop),
            )]));
        }
        let stem = archive_stem(&member.path);
        let mut entries = Vec::with_capacity(report.written.len() + report.refused.len());
        let mut sources = Vec::with_capacity(entries.capacity());
        for written in &report.written {
            match EntryPath::admit(&format!("{stem}/{}", written.path)) {
                Ok(child) => {
                    entries.push(ExpandedEntry {
                        path: child.as_str().to_string(),
                        size: written.bytes,
                        outcome: MemberOutcome::Pending,
                        reason: None,
                    });
                    sources.push(Some(written.path.clone()));
                }
                Err(_) => {
                    lost.extend(lost_book(&format!("{stem}/{}", written.path)));
                    entries.push(ExpandedEntry {
                        path: written.path.as_str().to_string(),
                        size: 0,
                        outcome: MemberOutcome::Refused,
                        reason: Some("path".to_string()),
                    });
                    sources.push(None);
                }
            }
        }
        for refused in &report.refused {
            // A system file such as `._01.mp3` is not a part of the book.
            if refused.reason != RefusalReason::SystemFile {
                lost.extend(lost_book(&format!("{stem}/{}", refused.name)));
            }
            entries.push(ExpandedEntry {
                path: refused.name.clone(),
                size: 0,
                outcome: MemberOutcome::Refused,
                reason: Some(refusal_code(refused.reason).to_string()),
            });
            sources.push(None);
        }
        let first =
            add_expanded_members(self.library, &self.batch.id, member.member_no, &entries).await?;
        // Another upload may have taken the room since it was read.
        let quota = match self.batch.source {
            IngestSource::Upload => Some(StagingQuota {
                user_id: self.batch.user_id,
                max_staged_bytes: uploads.max_staged_bytes,
            }),
            IngestSource::Intake => None,
        };
        let fits = settle_expansion(
            self.library,
            &self.batch.id,
            member.member_no,
            quota,
            stop_code(StopReason::TotalExceeded),
        )
        .await?;
        if !fits {
            let _ = tokio::fs::remove_dir_all(&out).await;
            return Ok(Err(unsettled(member.member_no, first, &entries)));
        }
        let mut children = Vec::new();
        for (offset, (entry, source)) in entries.iter().zip(sources).enumerate() {
            let Some(source) = source else { continue };
            let child_no = first + u32::try_from(offset)?;
            let from = source
                .components()
                .fold(out.clone(), |dir, part| dir.join(part));
            let to = self.staged(child_no);
            if let Some(parent) = to.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::rename(&from, &to).await?;
            children.push(Candidate {
                member_no: child_no,
                path: entry.path.clone(),
            });
        }
        let _ = tokio::fs::remove_dir_all(&out).await;
        let _ = tokio::fs::remove_file(path).await;
        Ok(Ok(children))
    }

    /// Resolves `group` into an edition held by the uploader and writes its
    /// files to every destination.
    ///
    /// # Returns
    ///
    /// The outcome of each of the group's members.
    async fn store_book(
        &self,
        group: &BookGroup,
        destinations: &[OwnerDestination],
    ) -> anyhow::Result<Vec<OutcomeUpdate>> {
        let all = |result: MemberOutcome, reason: Option<&str>, edition_id: Option<&str>| {
            group_members(group)
                .map(|member_no| OutcomeUpdate {
                    member_no,
                    outcome: result,
                    reason: reason.map(str::to_string),
                    edition_id: edition_id.map(str::to_string),
                })
                .collect::<Vec<_>>()
        };
        let Some(first) = group.audio.first() else {
            return Ok(Vec::new());
        };
        let first_path = self.staged(first.member_no);
        let read = self.read_audio(group).await?;
        let tags = read.first().and_then(|file| file.tags.clone());
        let runtime_ms = runtime_of(&read).filter(|_| !group.incomplete);
        let evidence = identify::evidence(group, tags.as_ref(), runtime_ms);
        let digest = staging::sha256_file(&first_path).await?;
        let product_id = digest.get(..32).unwrap_or(&digest);
        let draft = identify::listing_draft(&evidence, product_id, self.reporter().await?);
        let Ok(listing) = Listing::from_draft(&draft) else {
            return Ok(all(MemberOutcome::Failed, Some("unlisted"), None));
        };
        let plan = self
            .library
            .record_listing(
                &listing,
                &HoldingDraft {
                    holder: Holder::Patron(self.batch.user_id),
                    entitlement: Entitlement::Own,
                    access: Some(bookclerk_resolve::HoldingAccess::Available),
                    purchased_at: Some(Utc::now().to_rfc3339()),
                },
            )
            .await?;
        let edition_id = plan.listing.edition_id.clone();
        let named = match plan.link {
            LinkReason::Pinned | LinkReason::Listing | LinkReason::StrongIdentifier => true,
            LinkReason::WeakIdentifier | LinkReason::New => false,
        };
        let result = if named || evidence.identified() {
            MemberOutcome::Matched
        } else {
            MemberOutcome::NeedsReview
        };
        if self
            .library
            .edition_acquisition(&edition_id)
            .await?
            .is_some_and(|acquired| acquired.status == AcquireStatus::Acquired)
        {
            return Ok(all(MemberOutcome::Duplicate, None, Some(&edition_id)));
        }
        let Some(holding_id) =
            patron_holding_id(self.library, &plan.listing.id, self.batch.user_id).await?
        else {
            return Ok(all(
                MemberOutcome::Failed,
                Some("holding_missing"),
                Some(&edition_id),
            ));
        };
        let context = naming_context(&evidence, &edition_id);
        let mut primary = None;
        // The group's files are recorded under a writer of their own, and
        // audio ahead of its write is recorded incomplete, so the probe walk
        // waits for the bytes and no other write can complete these rows.
        let writer = AcquireWriter::for_run();
        for destination in destinations {
            let files = self.plan_files(group, &read, destination, &context);
            for (index, file) in files.iter().enumerate() {
                let owner = FileOwner::Edition(edition_id.clone());
                let recorded = self
                    .library
                    .record_run_edition_file(
                        destination.id.as_str(),
                        &file.key,
                        &owner,
                        file.role,
                        None,
                        None,
                        // The plan lists the audio first, in playing order.
                        match file.role {
                            FileRole::Audio | FileRole::Part | FileRole::Chapter => {
                                PlayingPosition::from_index(index)
                            }
                            FileRole::Pdf
                            | FileRole::Cover
                            | FileRole::Sidecar
                            | FileRole::Transcript
                            | FileRole::Epub => None,
                        },
                        &writer,
                    )
                    .await?;
                if recorded == RecordedFile::Refused {
                    return Ok(all(
                        MemberOutcome::Failed,
                        Some("key_taken"),
                        Some(&edition_id),
                    ));
                }
                if let Err(err) = self.write(destination, file, &evidence.title).await {
                    warn!(batch = %self.batch.id, destination = %destination.id, key = %file.key, error = %err, "storing an uploaded file failed");
                    // A record the edition already had stays (the
                    // destination may have kept its earlier bytes); it was
                    // marked incomplete for this write, so complete it
                    // again for the probe walk.
                    if recorded == RecordedFile::TakenOver {
                        if let Err(err) = self
                            .library
                            .clear_edition_file_probe(
                                destination.id.as_str(),
                                &file.key,
                                &owner,
                                &writer,
                            )
                            .await
                        {
                            warn!(batch = %self.batch.id, destination = %destination.id, key = %file.key, error = %err, "could not complete a failed upload's file record");
                        }
                    }
                    return Ok(all(
                        MemberOutcome::Failed,
                        Some("storage_write_failed"),
                        Some(&edition_id),
                    ));
                }
                // The bytes are on the destination: the row is complete.
                if let Err(err) = self
                    .library
                    .clear_edition_file_probe(destination.id.as_str(), &file.key, &owner, &writer)
                    .await
                {
                    warn!(batch = %self.batch.id, destination = %destination.id, key = %file.key, error = %err, "could not mark an uploaded file's record complete");
                }
            }
            self.describe_copy(&edition_id, destination, &files, &read, &writer)
                .await;
            if primary.is_none() {
                primary = files.first().map(|file| file.key.clone());
            }
        }
        if primary.is_some() {
            self.check_files(&edition_id, &read).await;
        }
        let Some(primary) = primary else {
            return Ok(all(
                MemberOutcome::Failed,
                Some("no_destination"),
                Some(&edition_id),
            ));
        };
        if !record_ingest_acquired(self.library, &edition_id, &holding_id, &primary).await? {
            return Ok(all(
                MemberOutcome::Failed,
                Some("holding_missing"),
                Some(&edition_id),
            ));
        }
        if evidence.asin.is_some() {
            self.queue_chapter_align(&edition_id).await;
        }
        Ok(all(result, None, Some(&edition_id)))
    }

    /// Queues the alignment of a metadata provider's chapters to the copy
    /// just stored (`docs/adr/edition-chapters.md`, decision 3). Best
    /// effort: the book is stored either way, and an Administrator can ask
    /// for the alignment again.
    async fn queue_chapter_align(&self, edition_id: &str) {
        match crate::chapter_align::enqueue_chapter_align(
            self.state,
            edition_id,
            JobTrigger::Scheduler,
        )
        .await
        {
            Ok(AdmitJob::Created(_) | AdmitJob::Duplicate(_)) => {}
            Ok(AdmitJob::QueueFull) => {
                warn!(batch = %self.batch.id, edition = %edition_id, "job queue is full; chapter alignment not queued");
            }
            Err(err) => {
                warn!(batch = %self.batch.id, edition = %edition_id, error = %err, "could not queue the chapter alignment");
            }
        }
    }

    /// Reads the tags of each of `group`'s audio files, in play order. A
    /// file the tag reader cannot read is kept with no tags: it is stored
    /// either way.
    ///
    /// # Errors
    ///
    /// Returns an error when a staged file is missing.
    async fn read_audio(&self, group: &BookGroup) -> anyhow::Result<Vec<ReadAudio>> {
        let mut read = Vec::with_capacity(group.audio.len());
        for candidate in &group.audio {
            let path = self.staged(candidate.member_no);
            let size = tokio::fs::metadata(&path).await?.len();
            let tags = bookclerk_media::pool()
                .read_tags(size, &bookclerk_media::FileRange::new(&path))
                .await
                .ok();
            read.push(ReadAudio {
                member_no: candidate.member_no,
                path: candidate.path.clone(),
                size,
                tags,
            });
        }
        Ok(read)
    }

    /// Checks what `group`'s files say against what the library knows of
    /// the edition (`docs/adr/audio-streams.md`, decision 5): their
    /// running time, stream languages and embedded cover. The embedded
    /// cover is fingerprinted and recorded as the batch's cover claim. A
    /// mismatch flags the edition for review; the upload goes on either
    /// way, and a failure is logged.
    async fn check_files(&self, edition_id: &str, read: &[ReadAudio]) {
        let parts = file_parts(read);
        let (facts, _) = facts_of(&parts);
        let staged: Vec<PathBuf> = read
            .iter()
            .map(|audio| self.staged(audio.member_no))
            .collect();
        let paths: Vec<&Path> = staged.iter().map(PathBuf::as_path).collect();
        let records: Vec<Option<bookclerk_media::TagRecord>> =
            read.iter().map(|audio| audio.tags.clone()).collect();
        let source_id = format!("upload-{}", self.batch.id);
        let cover =
            embedded_cover_print(&bookclerk_media::pool(), self.library, &paths, &records).await;
        if let Some((sha, _)) = &cover {
            if let Err(err) = self
                .library
                .record_embedded_cover(edition_id, &source_id, sha)
                .await
            {
                warn!(batch = %self.batch.id, edition = %edition_id, error = %err, "could not record an upload's embedded cover");
            }
        }
        let known = match self.library.edition_expectation(edition_id).await {
            Ok(known) => known.unwrap_or_default(),
            Err(err) => {
                warn!(batch = %self.batch.id, edition = %edition_id, error = %err, "could not read the edition to check an upload");
                return;
            }
        };
        let listed_cover = match (&cover, known.cover_url.as_deref()) {
            (Some(_), Some(url)) => {
                use sha2::Digest as _;
                let key = hex::encode(sha2::Sha256::digest(url.trim().as_bytes()));
                self.library
                    .cover_fingerprint_for_url(&key)
                    .await
                    .ok()
                    .flatten()
                    .map(|(_, print)| print.fingerprint)
            }
            _ => None,
        };
        let expected = Expected {
            runtimes_ms: known.runtime_ms.into_iter().collect(),
            chapter_lists: Vec::new(),
            language: known.language,
            cover_distance: cover
                .as_ref()
                .zip(listed_cover)
                .map(|((_, embedded), listed)| (embedded ^ listed).count_ones()),
        };
        let findings = check_evidence(&facts, &expected);
        if findings.verdict == bookclerk_library::EvidenceVerdict::Mismatch {
            let reasons: Vec<&str> = findings.reasons.iter().map(|r| r.as_str()).collect();
            warn!(
                batch = %self.batch.id,
                edition = %edition_id,
                reasons = %reasons.join(","),
                "an uploaded book's files disagree with its edition; it is flagged for review"
            );
        }
        let source = bookclerk_library::EvidenceSource::Upload(self.batch.id.to_string());
        if let Err(err) = self
            .library
            .record_evidence_check(edition_id, &source, findings.verdict, &findings.reasons)
            .await
        {
            warn!(batch = %self.batch.id, edition = %edition_id, error = %err, "could not record an upload's check");
        }
    }

    /// Records what the tag reader found in the copy just written to
    /// `destination`: each audio file's probe and stream, then the chapters
    /// the files carry as the copy's
    /// [`ChapterSource::File`](bookclerk_library::ChapterSource::File)
    /// claims, one per language a stream of a single file has its own
    /// list in (`docs/adr/edition-chapters.md`). A probe is stored only while
    /// `writer`, the write that recorded the files, still holds the row.
    /// Best effort: the files are stored either way, so a failure is logged
    /// and the upload goes on.
    async fn describe_copy(
        &self,
        edition_id: &str,
        destination: &OwnerDestination,
        files: &[PlannedFile],
        read: &[ReadAudio],
        writer: &AcquireWriter,
    ) {
        let owner = FileOwner::Edition(edition_id.to_string());
        let mut keys = Vec::new();
        for file in files {
            let Some(audio) = read.iter().find(|audio| audio.member_no == file.member_no) else {
                continue;
            };
            keys.push(file.key.clone());
            let Some(tags) = &audio.tags else { continue };
            let probed = bookclerk_media::AudioProbe::from_record(audio.size, tags);
            let probe = FileProbe {
                content_type: probed.content_type.to_string(),
                bitrate_kbps: probed
                    .bitrate_kbps
                    .map(|kbps| kbps.min(FileProbe::MAX_BITRATE_KBPS)),
                lossless: probed.lossless,
                source_store: None,
            };
            let streams = AudioStream::all_from_tags(&probed.streams, probed.duration_ms);
            let id = destination.id.as_str();
            let described = self
                .library
                .set_written_file_probe(id, &file.key, &owner, writer, &probe, &streams)
                .await;
            if let Err(err) = described {
                warn!(batch = %self.batch.id, destination = %destination.id, key = %file.key, error = %err, "could not store an uploaded file's probe");
            }
        }
        let parts = file_parts(read);
        let wide = file_chapters(&parts);
        // A book in parts has one timeline per part, so only one file's
        // streams can be placed.
        let (streams, default_language) = match read {
            [only] => only.tags.as_ref().map_or((Vec::new(), None), |tags| {
                (stream_chapters(tags), default_language(tags))
            }),
            _ => (Vec::new(), None),
        };
        if wide.is_none() && streams.is_empty() {
            return;
        }
        let listed_language = match self.library.playback_edition(edition_id).await {
            Ok(edition) => edition.and_then(|edition| edition.language),
            Err(err) => {
                // Without it the streams cannot be told apart from the
                // edition's own reading; recording none beats misfiling them.
                warn!(batch = %self.batch.id, error = %err, "could not read an upload's edition language; its chapters are not recorded");
                return;
            }
        };
        let claims = file_chapter_claims(
            &copy_source_id(destination.id.as_str(), &keys),
            wide.as_ref(),
            &streams,
            listed_language.as_deref(),
            default_language.as_deref(),
        );
        for claim in claims.iter().filter(|claim| !claim.list.is_empty()) {
            if let Err(err) = self.library.record_chapter_claim(edition_id, claim).await {
                warn!(batch = %self.batch.id, destination = %destination.id, error = %err, "could not record an upload's chapters");
            }
        }
    }

    /// The keys `group`'s files take on `destination`: the first audio file
    /// under the edition's naming, the rest as numbered parts, and extras
    /// beside them under their own names. An audio file is stored as the
    /// media type of the container the tag reader found in it (a WebM file
    /// named `.mka` is WebM), else as its extension says.
    fn plan_files(
        &self,
        group: &BookGroup,
        read: &[ReadAudio],
        destination: &OwnerDestination,
        context: &NamingContext,
    ) -> Vec<PlannedFile> {
        let options = &destination.options;
        let templates = options.naming_templates();
        let key_for = |ctx: &NamingContext, ext: &str| {
            storage_key_with_contexts(
                context,
                ctx,
                Some(templates.folder.as_str()),
                Some(templates.file.as_str()),
                ext,
                &options.replacement_characters,
                options.path_limits,
            )
        };
        let mut files = Vec::new();
        let mut folder = String::new();
        for (index, candidate) in group.audio.iter().enumerate() {
            let ext = extension(&candidate.path);
            let key = if index == 0 {
                key_for(context, &ext)
            } else {
                let mut part = context.clone();
                let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
                part.call_number = part.call_number.map(|id| format!("{id}-p{number:03}"));
                part.asin = format!("{}-p{number:03}", part.asin);
                part.chapter_number = Some(number);
                key_for(&part, &ext)
            };
            if index == 0 {
                folder = key
                    .rsplit_once('/')
                    .map_or_else(String::new, |(dir, _)| dir.to_string());
            }
            files.push(PlannedFile {
                member_no: candidate.member_no,
                key,
                role: FileKind::Audio.role(index == 0),
                content_type: read
                    .iter()
                    .find(|audio| audio.member_no == candidate.member_no)
                    .and_then(|audio| audio.tags.as_ref())
                    .map_or_else(|| content_type(&ext), |tags| tags.container.content_type()),
            });
        }
        // Extras lose their folders, so two discs may each bring a
        // `cover.jpg`: a name already taken gets a name of its own rather
        // than replacing the file that has it.
        let mut taken: HashSet<String> = files.iter().map(|f| f.key.to_lowercase()).collect();
        // How many extras had each name, so numbering goes on from there.
        let mut seen: HashMap<String, u32> = HashMap::new();
        for (candidate, kind) in &group.extras {
            let count = seen
                .entry(safe_name(&candidate.path).to_lowercase())
                .or_default();
            *count = count.saturating_add(1);
            let key = extra_names(&candidate.path, *count)
                .map(|name| {
                    if folder.is_empty() {
                        name
                    } else {
                        format!("{folder}/{name}")
                    }
                })
                .find(|key| taken.insert(key.to_lowercase()))
                .unwrap_or_default();
            files.push(PlannedFile {
                member_no: candidate.member_no,
                key,
                role: kind.role(false),
                content_type: content_type(&extension(&candidate.path)),
            });
        }
        files
    }

    /// Streams one staged file to `destination`.
    async fn write(
        &self,
        destination: &OwnerDestination,
        file: &PlannedFile,
        title: &str,
    ) -> anyhow::Result<()> {
        let path = self.staged(file.member_no);
        let handle = tokio::fs::File::open(&path).await?;
        let len = handle.metadata().await?.len();
        let meta = ObjectMeta {
            content_type: Some(file.content_type.to_string()),
            content_length: Some(len),
            title: Some(title.to_string()),
            ..ObjectMeta::default()
        };
        let written = destination
            .backend
            .put_stream(&file.key, Box::pin(handle), meta)
            .await?;
        if written.bytes_written != len {
            bail!("wrote {} of {len} bytes", written.bytes_written);
        }
        Ok(())
    }
}

/// One staged audio file and what the tag reader found in it.
#[derive(Debug, Clone)]
struct ReadAudio {
    /// The member whose bytes it is.
    member_no: u32,
    /// Its path in the batch.
    path: String,
    /// Its size in bytes.
    size: u64,
    /// Its tags; `None` when the reader could not read it.
    tags: Option<bookclerk_media::TagRecord>,
}

/// `read` as the evidence checks take a book's files, in play order.
fn file_parts(read: &[ReadAudio]) -> Vec<FilePart<'_>> {
    read.iter()
        .map(|audio| FilePart {
            path: &audio.path,
            tags: audio.tags.as_ref(),
        })
        .collect()
}

/// The running time of the whole book in milliseconds: what its files
/// state, added up; `None` when any of them states none.
fn runtime_of(read: &[ReadAudio]) -> Option<u64> {
    facts_of(&file_parts(read)).0.runtime_ms
}

/// One file of a book and where it goes on one destination.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PlannedFile {
    /// The member whose bytes it is.
    member_no: u32,
    /// Its storage key.
    key: String,
    /// Its `edition_files` role.
    role: bookclerk_library::FileRole,
    /// Its MIME type.
    content_type: &'static str,
}

/// Every member of `group`, audio first.
fn group_members(group: &BookGroup) -> impl Iterator<Item = u32> + '_ {
    group
        .audio
        .iter()
        .map(|candidate| candidate.member_no)
        .chain(
            group
                .extras
                .iter()
                .map(|(candidate, _)| candidate.member_no),
        )
}

/// The naming context of the edition the evidence resolved to.
fn naming_context(evidence: &identify::Evidence, edition_id: &str) -> NamingContext {
    let join = |names: &[String]| (!names.is_empty()).then(|| names.join(", "));
    NamingContext {
        asin: evidence.asin.clone().unwrap_or_default(),
        title: evidence.title.clone(),
        subtitle: evidence.subtitle.clone(),
        authors: join(&evidence.authors),
        narrators: join(&evidence.narrators),
        series: evidence.series.clone(),
        series_index: evidence.series_position.clone(),
        year_published: evidence
            .published_at
            .as_deref()
            .and_then(|date| date.get(..4))
            .and_then(|year| year.parse().ok()),
        language: evidence.language.clone(),
        length_minutes: evidence.duration_minutes,
        call_number: call_number(edition_id),
        ..NamingContext::default()
    }
}

/// The lower-case extension of `path`, or `bin` when it has none.
fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map_or_else(|| "bin".to_string(), |(_, ext)| ext.to_ascii_lowercase())
}

/// The MIME type stored with a file of extension `ext`.
fn content_type(ext: &str) -> &'static str {
    match ext {
        "mp3" => "audio/mpeg",
        "m4a" | "m4b" | "mp4" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "mka" | "mkv" => "audio/x-matroska",
        "webm" => "audio/webm",
        "epub" => "application/epub+zip",
        "pdf" => "application/pdf",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "txt" | "cue" | "nfo" | "chapters" | "lrc" | "srt" => "text/plain",
        "vtt" => "text/vtt",
        "json" => "application/json",
        "xml" | "opf" => "application/xml",
        _ => "application/octet-stream",
    }
}

/// The last part of `path` with anything but letters, digits, spaces and
/// `.`, `-`, `_`, `(`, `)` replaced, never empty and never hidden.
fn safe_name(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_' | '(' | ')') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_start_matches('.').trim().to_string();
    if cleaned.is_empty() {
        "file".to_string()
    } else {
        cleaned
    }
}

/// The names the extra at `path` may be stored under, best first: its own,
/// its own after its disc folder's (`CD2 cover.jpg`), then numbered ones
/// (`cover (2).jpg`) from `nth`, or 2, without end.
fn extra_names(path: &str, nth: u32) -> impl Iterator<Item = String> {
    let own = safe_name(path);
    let with_disc = identify::disc_folder(path).map(|disc| safe_name(&format!("{disc} {own}")));
    let (stem, ext) = own
        .rsplit_once('.')
        .map_or((own.clone(), String::new()), |(stem, ext)| {
            (stem.to_string(), format!(".{ext}"))
        });
    std::iter::once(own)
        .chain(with_disc)
        .chain((nth.max(2)..).map(move |n| format!("{stem} ({n}){ext}")))
}

/// The book that lacks audio when the file at `path` cannot be used: an
/// audio file's own book, or the one an archive's files would have joined
/// (`Dune/CD2.zip` is a disc of `Dune`); `None` for a cover, an ebook or a
/// sidecar.
fn lost_book(path: &str) -> Option<BookKey> {
    match FileKind::of(path) {
        FileKind::Audio => Some(BookKey::of_file(path)),
        FileKind::Other => Some(BookKey::of_folder(&archive_stem(path))),
        FileKind::Epub | FileKind::Pdf | FileKind::Image | FileKind::Sidecar => None,
    }
}

/// The folder an archive's entries go under: its path without the
/// extension (`Books/Dune.zip` becomes `Books/Dune`; `x.tar.gz` becomes
/// `x`).
fn archive_stem(path: &str) -> String {
    let (folder, name) = path
        .rsplit_once('/')
        .map_or(("", path), |(folder, name)| (folder, name));
    let lower = name.to_ascii_lowercase();
    let cut = [".tar.gz", ".tgz", ".zip", ".tar"]
        .iter()
        .find(|ext| lower.ends_with(*ext))
        .map_or(name.len(), |ext| name.len() - ext.len());
    let stem = match name.get(..cut) {
        Some(stem) if !stem.is_empty() => stem,
        _ => "archive",
    };
    if folder.is_empty() {
        stem.to_string()
    } else {
        format!("{folder}/{stem}")
    }
}

/// The stable reason of a refused archive entry.
fn refusal_code(reason: RefusalReason) -> &'static str {
    match reason {
        RefusalReason::Path { .. } => "path",
        RefusalReason::Clash { .. } => "path_clash",
        RefusalReason::Link => "link",
        RefusalReason::Special => "special_file",
        RefusalReason::Encrypted => "encrypted",
        RefusalReason::Compression => "unsupported_compression",
        RefusalReason::NestedArchive => "nested_archive",
        RefusalReason::EntryTooLarge => "too_large",
        RefusalReason::RatioExceeded => "ratio_exceeded",
        RefusalReason::Overlap => "overlap",
        RefusalReason::SystemFile => "system_file",
        RefusalReason::Corrupt => "corrupt",
        RefusalReason::WriteFailed => "write_failed",
    }
}

/// Held while an archive is expanded and its entries are recorded, so the
/// free disk and the quota read before one expansion still hold for it.
static EXPANDING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How often a job waiting for [`EXPANDING`] looks whether it is cancelled.
const CANCEL_POLL: Duration = Duration::from_millis(500);

/// Waits for `lock`, asking `check` meanwhile whether to go on: the archive
/// that holds [`EXPANDING`] may take the media worker's whole deadline.
///
/// # Errors
///
/// Returns the failure of `check`, such as a cancelled job's.
async fn turn_of(
    lock: &tokio::sync::Mutex<()>,
    check: impl Fn() -> anyhow::Result<()>,
) -> anyhow::Result<tokio::sync::MutexGuard<'_, ()>> {
    // One waiting future throughout, so the job keeps its place in line.
    let turn = lock.lock();
    tokio::pin!(turn);
    loop {
        tokio::select! {
            turn = &mut turn => return Ok(turn),
            () = tokio::time::sleep(CANCEL_POLL) => check()?,
        }
    }
}

/// Most bytes an archive may expand to under its uploader's quota: what the
/// rest of their live uploads leave. The archive's own bytes do not count
/// against its contents, which replace it.
///
/// # Arguments
///
/// * `max_staged` - The `uploads.max_staged_bytes` setting.
/// * `staged` - What the person has staged, the archive included.
/// * `archive` - The archive's size.
fn quota_for_expansion(max_staged: u64, staged: u64, archive: u64) -> u64 {
    max_staged.saturating_sub(staged.saturating_sub(archive))
}

/// The stable reason of an archive whose walk stopped.
fn stop_code(stop: StopReason) -> &'static str {
    match stop {
        StopReason::TooManyEntries => "archive_too_many_entries",
        StopReason::TotalExceeded => "archive_too_large",
        StopReason::Corrupt => "archive_corrupt",
    }
}

/// Wait before the first resumption of a broken drop folder read; it
/// doubles for each one after.
const INTAKE_COPY_BACKOFF: Duration = Duration::from_millis(500);

/// The storage an intake batch reads: the drop folder with that plugin
/// instance id deployed on this node.
///
/// Drop folders are never acquire destinations, so they are looked up
/// among the registry's intakes, not its destinations.
///
/// # Returns
///
/// `None` when no drop folder with that id runs here.
async fn intake_source(
    state: &AppState,
    instance: &str,
) -> Option<std::sync::Arc<dyn bookclerk_storage::StorageBackend>> {
    let deployed = state
        .storage_registry()
        .await
        .intakes()
        .into_iter()
        .find(|intake| intake.id.as_str() == instance)
        .map(|intake| intake.backend);
    #[cfg(any(test, feature = "test-support"))]
    if deployed.is_none() {
        // Tests stand local folders in for guests they cannot spawn.
        let files_dir = state.config.read().await.paths().files_dir.clone();
        let root = crate::node_api::uploads::test_intake(&files_dir, instance)?;
        let backend: std::sync::Arc<dyn bookclerk_storage::StorageBackend> =
            std::sync::Arc::new(bookclerk_storage::LocalFsBackend::new(root).ok()?);
        return Some(backend);
    }
    deployed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_cancelled_job_stops_waiting_for_its_turn_to_expand() {
        let lock = tokio::sync::Mutex::new(());
        let held = lock.lock().await;
        let waited = turn_of(&lock, || bail!("cancelled")).await;
        assert!(waited.is_err());
        drop(held);
        assert!(turn_of(&lock, || bail!("cancelled")).await.is_ok());
    }

    #[test]
    fn an_expansion_gets_what_the_other_uploads_leave() {
        assert_eq!(quota_for_expansion(100, 60, 60), 100);
        assert_eq!(quota_for_expansion(100, 90, 60), 70);
        assert_eq!(quota_for_expansion(100, 170, 60), 0);
    }

    #[test]
    fn an_archive_that_does_not_fit_fails_with_its_waiting_entries() {
        let entry = |outcome| ExpandedEntry {
            path: "Book/one.mp3".into(),
            size: 1,
            outcome,
            reason: None,
        };
        let entries = [
            entry(MemberOutcome::Pending),
            entry(MemberOutcome::Refused),
            entry(MemberOutcome::Pending),
        ];
        let failed = unsettled(2, 7, &entries);
        let members: Vec<_> = failed.iter().map(|update| update.member_no).collect();
        assert_eq!(members, [2, 7, 9]);
        let mut summary = IngestSummary::default();
        summary.count(&failed);
        assert_eq!(summary.failed, 3);
        assert_eq!(summary.refused, 0);
    }

    #[test]
    fn archive_entries_go_under_the_archive_name() {
        assert_eq!(archive_stem("Dune.zip"), "Dune");
        assert_eq!(archive_stem("Books/Dune.TAR.GZ"), "Books/Dune");
        assert_eq!(archive_stem("Books/x.tgz"), "Books/x");
        assert_eq!(archive_stem(".zip"), "archive");
        assert_eq!(archive_stem("noext"), "noext");
    }

    #[test]
    fn extras_keep_safe_names() {
        assert_eq!(safe_name("Book/cover art?.jpg"), "cover art_.jpg");
        assert_eq!(safe_name("Book/.hidden"), "hidden");
        assert_eq!(safe_name("Book/..."), "file");
        assert_eq!(extension("Book/A.M4B"), "m4b");
        assert_eq!(extension("Book/none"), "bin");
        assert_eq!(content_type("m4b"), "audio/mp4");
        assert_eq!(content_type("exe"), "application/octet-stream");
    }

    #[test]
    fn lost_audio_and_archives_name_the_book_that_lacks_them() {
        let book = Some(BookKey::of_folder("Dune"));
        assert_eq!(lost_book("Dune/02.mp3"), book);
        assert_eq!(lost_book("Dune/CD2/01.mp3"), book);
        assert_eq!(lost_book("Dune/CD2.zip"), book);
        assert_eq!(lost_book("Dune.tar.gz"), book);
        assert_ne!(lost_book("Dune/notes.exe"), book);
        for path in ["Dune/cover.jpg", "Dune/a.pdf", "Dune/a.epub", "Dune/a.cue"] {
            assert_eq!(lost_book(path), None, "{path}");
        }
    }

    #[test]
    fn extras_with_one_name_get_names_of_their_own() {
        let names = |path| extra_names(path, 1).take(3).collect::<Vec<_>>();
        assert_eq!(
            names("Book/CD2/cover.jpg"),
            ["cover.jpg", "CD2 cover.jpg", "cover (2).jpg"]
        );
        assert_eq!(names("Book/a?.txt"), ["a_.txt", "a_ (2).txt", "a_ (3).txt"]);
        assert_eq!(extra_names("a?.txt", 7).nth(1).unwrap(), "a_ (7).txt");
    }

    #[test]
    fn a_book_with_an_unreadable_part_has_no_running_time() {
        let part = |minutes: Option<u32>| ReadAudio {
            member_no: 0,
            path: "Book/1.m4b".into(),
            size: 1,
            tags: minutes.map(|minutes| {
                let track = bookclerk_tags::fixtures::FixtureTrack {
                    id: 1,
                    enabled: true,
                    alt_group: 0,
                    language: *b"eng",
                    extended_language: None,
                    name: None,
                    dash_role: None,
                    duration_ms: minutes * 60_000,
                    btrt_bits: None,
                };
                bookclerk_tags::read_all(&bookclerk_tags::fixtures::multitrack_m4b(&[track]))
                    .unwrap()
            }),
        };
        assert_eq!(
            runtime_of(&[part(Some(60)), part(Some(30))]),
            Some(5_400_000)
        );
        assert_eq!(runtime_of(&[part(Some(60)), part(None)]), None);
        assert_eq!(runtime_of(&[]), None);
    }

    #[test]
    fn summaries_count_each_outcome() {
        let mut summary = IngestSummary::default();
        summary.count(&[
            outcome(0, MemberOutcome::Matched, "x"),
            outcome(1, MemberOutcome::NeedsReview, "x"),
            outcome(2, MemberOutcome::Refused, "x"),
            outcome(3, MemberOutcome::Pending, "x"),
        ]);
        assert_eq!(
            summary,
            IngestSummary {
                matched: 1,
                needs_review: 1,
                refused: 1,
                ..IngestSummary::default()
            }
        );
    }

    #[test]
    fn the_naming_context_carries_the_call_number() {
        let evidence = identify::Evidence {
            title: "Dune".into(),
            authors: vec!["Frank Herbert".into(), "Brian Herbert".into()],
            published_at: Some("1965-08-01T00:00:00Z".into()),
            ..identify::Evidence::default()
        };
        let id = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b";
        let context = naming_context(&evidence, id);
        assert_eq!(context.call_number, call_number(id));
        assert_eq!(
            context.authors.as_deref(),
            Some("Frank Herbert, Brian Herbert")
        );
        assert_eq!(context.year_published, Some(1965));
    }
}
