//! The library takes a copy a branch offered through its own acquire
//! (`docs/adr/copy-sources.md`).
//!
//! | Request | Answer |
//! |---|---|
//! | `copy.offer {job_id, fence, holding_id, files}` or `catalog.offer {fence, store, product_id, marketplace?, digest, files}` (node socket) | `upload.granted {upload_id, sealed_token, expires_in_secs}`, `lost`, or `error {code: "refused" \| "unavailable"}` |
//! | `PUT /api/node/v1/uploads/{upload_id}/files/{n}` | 200 `received`, or 409 `lost` / 422 `refused` |
//! | `POST /api/node/v1/uploads/{upload_id}/commit` | 202 `taking`, then 200 `committed`, or 409 `lost` / 422 `refused` |
//!
//! A branch acquiring a title for its library (or sharing a title of its
//! own library the library wants, `catalog.offer`) offers the files of the
//! copy it holds, each with what it is (its role and place in the playing
//! order), its size and digest, and never names a storage key on the
//! library. The files stream to the upload endpoint resumably and are kept
//! aside in a staging folder on the receiving node ([`staged_file`]).
//!
//! The commit takes them: the receiving node runs its own acquire of the
//! title (`crate::jobs::take_offered_copy`), whose pipeline is handed the
//! staged files as a library copy ([`StagedCopies`]) and converts, names,
//! tags, writes and records them exactly as it would a store download. That
//! acquire can outlast one request, so the first commit starts it and
//! answers 202 `taking`; the branch commits again until the answer is
//! `committed` (the title is acquired here) or `refused` (with why).
//!
//! The files' room is reserved in the scratch quota that acquires share
//! (`jobs.temp_quota_bytes`) when the offer is granted,
//! and their take moves them into its acquire with that reservation, so an
//! offered copy is on disk once and counted once.
//!
//! What a take is doing is kept in this process only. A node restarted
//! before the take moved a file finds the upload still open with every file
//! staged, and the branch's next commit starts the take again; once files
//! were moved, that commit is refused `files_missing` and a later offer
//! sends the title again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use axum::response::Response;
use bookclerk_acquire::{
    release_scratch, LibraryCopies, LibraryCopy, LibraryCopyError, LibraryCopyFile,
    LibraryCopyListing,
};
use bookclerk_control_plane::{
    commit_copy_offer, load_upload, record_offer_download, refuse_catalog_title, upload_fence_live,
    UploadCommit, UploadSession,
};
use bookclerk_library::{AcquireWriter, CopySupplier, FileProbe, FileRole, LibraryStore};
use bookclerk_node_proto::{CopyRole, OfferedFile};
use bookclerk_source::ScratchDenied;

use super::uploads::{abort_and_discard, answer, lost, refused, unavailable};
use crate::api::AppState;

/// Where the files of offer `upload_id` are kept aside on this node until
/// its commit takes them.
#[must_use]
#[doc(hidden)]
pub fn staging_dir(files_dir: &Path, upload_id: &str) -> PathBuf {
    files_dir.join("offers").join(upload_id)
}

/// Where file `index` of offer `upload_id` is kept aside.
#[must_use]
#[doc(hidden)]
pub fn staged_file(files_dir: &Path, upload_id: &str, index: usize) -> PathBuf {
    staging_dir(files_dir, upload_id).join(index.to_string())
}

/// Reserves the room of a granted offer's files in the scratch quota that
/// acquires share (`jobs.temp_quota_bytes`), before any of them arrives,
/// leaving the work under way room to finish
/// ([`bookclerk_acquire::reserve_offer_scratch`]).
///
/// The reservation belongs to the upload and lasts until its files are
/// deleted ([`discard_staged`]) or its take moves them into the acquire's
/// work directory, which then holds it.
///
/// # Returns
///
/// The `refused` reason to answer after aborting the offer: `staging_full`
/// when other work holds the room now (the branch offers again later).
///
/// # Errors
///
/// Returns the library's failure when the quota cannot be checked.
pub(super) async fn reserve_staging(
    state: &AppState,
    library: &LibraryStore,
    upload_id: &str,
    offered: u64,
) -> Result<Option<&'static str>, String> {
    let (staging, cache_dir, quota) = {
        let cfg = state.config.read().await;
        (
            staging_dir(&cfg.paths().files_dir, upload_id),
            cfg.download_cache_dir(),
            cfg.jobs.temp_quota_bytes,
        )
    };
    match bookclerk_acquire::reserve_offer_scratch(
        library, &cache_dir, upload_id, &staging, offered, quota,
    )
    .await
    {
        Ok(()) => Ok(None),
        Err(ScratchDenied::Full { limit, needed }) => {
            tracing::info!(
                upload_id,
                needed,
                limit,
                "no scratch room for an offered copy now; the branch offers it again later"
            );
            // The refused attempt may have left an empty reservation.
            release_scratch(library, upload_id, &staging).await;
            Ok(Some("staging_full"))
        }
        Err(ScratchDenied::Unknown(err)) => Err(err),
    }
}

/// Deletes what offer `upload_id` kept aside here and drops its reservation
/// ([`reserve_staging`]); answers true once nothing of it is left (false
/// when the folder could not be removed, so a later sweep tries again).
pub(crate) async fn discard_staged(
    library: &LibraryStore,
    files_dir: &Path,
    upload_id: &str,
) -> bool {
    let staging = staging_dir(files_dir, upload_id);
    let gone = match tokio::fs::remove_dir_all(&staging).await {
        Ok(()) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(err) => {
            tracing::warn!(upload_id, error = %err, "could not delete an offer's staged files; the next sweep retries");
            false
        }
    };
    if gone {
        release_scratch(library, upload_id, &staging).await;
    }
    gone
}

/// Deletes every offer staging folder on this node whose upload is no
/// longer open (committed, aborted, or gone) and whose take is not running
/// here; answers how many it deleted.
///
/// The upload sweep settles sessions by their rows, and a committed or
/// aborted offer leaves no row to sweep, so a folder left behind by a crash,
/// a failed delete, or an offer another shared node aborted is found here,
/// from the folder itself.
#[doc(hidden)]
pub async fn sweep_orphaned_staging(library: &LibraryStore, files_dir: &Path) -> usize {
    // Before the directory read, so settled takes expire even when no
    // `offers` folder exists.
    evict_settled_takes();
    let Ok(mut entries) = tokio::fs::read_dir(files_dir.join("offers")).await else {
        return 0;
    };
    let mut deleted = 0;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Some(upload_id) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if takes()
            .get(&upload_id)
            .is_some_and(|(take, _)| *take == Take::Running)
        {
            continue;
        }
        match load_upload(library, &upload_id).await {
            Ok(Some(session)) if session.state == "open" => {}
            Ok(_) => {
                if discard_staged(library, files_dir, &upload_id).await {
                    tracing::info!(upload_id, "deleted an offer's staged files left behind");
                    deleted += 1;
                }
            }
            Err(err) => {
                tracing::warn!(upload_id, error = %err, "could not read a staged offer's upload; the next sweep retries");
            }
        }
    }
    deleted
}

/// How long a settled take's outcome waits for the branch's next commit
/// before it is forgotten; a commit after that reads the session instead.
#[doc(hidden)]
pub const TAKE_RETENTION: Duration = Duration::from_secs(60 * 60);

/// Forgets the outcomes of takes settled longer than [`TAKE_RETENTION`]
/// ago, so a branch that never commits again leaves nothing behind. A
/// running take is never forgotten.
#[doc(hidden)]
pub fn evict_settled_takes() {
    takes().retain(|_, (take, since)| *take == Take::Running || since.elapsed() < TAKE_RETENTION);
}

/// Where the take of one offer stands in this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Take {
    /// The acquire is running.
    Running,
    /// The acquire did not take the copy, for this stable reason; the next
    /// commit answers it and ends the offer.
    Refused(&'static str),
    /// The job's fence was lost by the time the acquire ended.
    Lost,
    /// The take committed the offer; commits answer `committed` without
    /// starting another.
    Committed,
}

/// The takes of this process, by upload id, with when each last changed.
static TAKES: LazyLock<Mutex<HashMap<String, (Take, Instant)>>> = LazyLock::new(Mutex::default);

/// Locks [`TAKES`]; a poisoned lock still holds whole entries.
fn takes() -> std::sync::MutexGuard<'static, HashMap<String, (Take, Instant)>> {
    TAKES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// True while offer `upload_id`'s take runs here: the sweep leaves such an
/// offer alone even once its token expired, since the take settles it.
#[doc(hidden)]
pub fn take_running(upload_id: &str) -> bool {
    matches!(takes().get(upload_id), Some((Take::Running, _)))
}

/// How the commit of an offer whose take this process knows is answered
/// without starting one; `None` when no take of `upload_id` was started.
///
/// A take that was refused reads as `taking`: the next commit answers how
/// it ended.
fn known_take(upload_id: &str) -> Option<Response> {
    takes().get(upload_id).map(|(take, _)| match take {
        Take::Committed => answer(StatusCode::OK, "committed", None),
        Take::Running | Take::Refused(_) | Take::Lost => taking(),
    })
}

/// Aborts offer `session` when its staged files are gone and no take of
/// this process has them; answers the commit then, or `None` when its take
/// may start.
///
/// Another commit of the offer may start its take while the files are
/// looked at, and the take moves them. So the takes are read again before
/// missing files are believed.
async fn refuse_without_files(
    state: &AppState,
    library: &LibraryStore,
    files_dir: &Path,
    session: &UploadSession,
) -> Option<Response> {
    if all_staged(files_dir, session).await {
        return None;
    }
    if let Some(answer) = known_take(&session.upload_id) {
        return Some(answer);
    }
    tracing::warn!(upload_id = %session.upload_id, "the staged files of an offer are gone (a restart ended its take); refusing it so the branch offers the title again");
    abort_and_discard(state, library, &session.upload_id).await;
    Some(refused("files_missing"))
}

/// Whether every file of `session` is still in its staging folder whole.
async fn all_staged(files_dir: &Path, session: &UploadSession) -> bool {
    for (index, file) in session.files.iter().enumerate() {
        let staged = staged_file(files_dir, &session.upload_id, index);
        if !tokio::fs::metadata(&staged)
            .await
            .is_ok_and(|meta| meta.len() == file.size)
        {
            return false;
        }
    }
    true
}

/// 202 `taking`: commit again to wait for the take.
fn taking() -> Response {
    answer(StatusCode::ACCEPTED, "taking", None)
}

/// The commit of offer `session` (`POST .../commit`): starts its take, or
/// answers how the take stands.
pub(super) async fn commit(
    state: &Arc<AppState>,
    library: &LibraryStore,
    session: &UploadSession,
) -> Response {
    if session.state == "committed" {
        return answer(StatusCode::OK, "committed", None);
    }
    // A take that ended answers once its offer is aborted; the entry stays
    // until then, so a commit racing the abort answers the same and never
    // starts another take.
    let ended = match takes().get(&session.upload_id).map(|(take, _)| *take) {
        Some(Take::Running) => return taking(),
        Some(Take::Committed) => return answer(StatusCode::OK, "committed", None),
        done => done,
    };
    match ended {
        Some(Take::Refused(reason)) => {
            abort_and_discard(state, library, &session.upload_id).await;
            takes().remove(&session.upload_id);
            return refused(reason);
        }
        Some(Take::Lost) => {
            abort_and_discard(state, library, &session.upload_id).await;
            takes().remove(&session.upload_id);
            return lost();
        }
        Some(Take::Running | Take::Committed) | None => {}
    }
    // Aborted (superseded, its fence lost, or ended by a refusal answered
    // already) with no take left to answer: nothing more will commit.
    if session.state != "open" {
        return refused("upload_aborted");
    }
    if !session.complete() {
        return refused("files_missing");
    }
    match upload_fence_live(library, session).await {
        Ok(true) => {}
        Ok(false) => {
            abort_and_discard(state, library, &session.upload_id).await;
            return lost();
        }
        Err(err) => {
            tracing::warn!(upload_id = %session.upload_id, error = %err, "offer fence check failed");
            return unavailable();
        }
    }
    let offer = session.files.clone();
    // Read before the take is marked running: nothing awaits between the
    // mark and the spawn, so a dropped request cannot strand the mark.
    let files_dir = state.config.read().await.paths().files_dir.clone();
    // A take moves the staged files into its acquire, so one cut short by a
    // restart leaves an offer whose files are gone: the branch offers the
    // title again.
    if let Some(answer) = refuse_without_files(state, library, &files_dir, session).await {
        return answer;
    }
    {
        let mut takes = takes();
        match takes.get(&session.upload_id).map(|(take, _)| *take) {
            Some(Take::Committed) => return answer(StatusCode::OK, "committed", None),
            Some(_) => return taking(),
            None => {}
        }
        takes.insert(session.upload_id.clone(), (Take::Running, Instant::now()));
    }
    let state = Arc::clone(state);
    let session = session.clone();
    let upload_id = session.upload_id.clone();
    let staged_in = files_dir.clone();
    let staged_for = library.clone();
    let run = bookclerk_config::task::spawn(async move {
        // The take and its commit run under one admission permit, against
        // the library read under it, so a database reload cannot swap the
        // library between them (as a durable worker holds one).
        let Ok(_permit) = crate::jobs::admission_permit(&state).await else {
            tracing::warn!(upload_id = %session.upload_id, "a database reload is under way; the next commit takes the offered copy");
            takes().remove(&session.upload_id);
            return;
        };
        let library = state.library.read().await.clone();
        let supplier = match supplier_of(&library, &session.node_id).await {
            Ok(supplier) => supplier,
            Err(err) => {
                tracing::warn!(upload_id = %session.upload_id, node_id = %session.node_id, error = %err, "could not read whose branch sent a copy; the next commit takes it");
                takes().remove(&session.upload_id);
                return;
            }
        };
        let outcome = match take(&state, &library, &session, &offer, &files_dir, supplier).await {
            // Committed: kept so a commit racing this one never starts a
            // second take.
            Take::Running => Take::Committed,
            ended => ended,
        };
        takes().insert(session.upload_id.clone(), (outcome, Instant::now()));
        let _ = discard_staged(&library, &files_dir, &session.upload_id).await;
    });
    // A take that panics settles as failed, so its offer does not answer
    // `taking` until a restart and its staged files go.
    bookclerk_config::task::spawn(async move {
        if run.await.is_err() {
            tracing::warn!(
                upload_id,
                "the take of an offered copy ended without an outcome"
            );
            takes().insert(
                upload_id.clone(),
                (Take::Refused("take_failed"), Instant::now()),
            );
            let _ = discard_staged(&staged_for, &staged_in, &upload_id).await;
        }
    });
    taking()
}

/// How many more times a failed offer commit is tried after its take.
const COMMIT_RETRIES: u32 = 3;

/// How long a failed offer commit waits before it is tried again.
const COMMIT_RETRY_DELAY: Duration = Duration::from_secs(2);

/// The branch `node_id` as the supplier of what it sent, with the person
/// who owns it now.
///
/// # Errors
///
/// Returns the database error, or that the branch is gone. The take then
/// does not start, so no copy is stored whose sender nobody could name.
async fn supplier_of(
    library: &LibraryStore,
    node_id: &str,
) -> bookclerk_library::Result<CopySupplier> {
    let node = bookclerk_control_plane::load_node(library, node_id).await?;
    Ok(CopySupplier {
        node_id: node_id.to_owned(),
        user_id: node.owner_user_id,
    })
}

/// Runs the take of offer `session` and commits the offer once the title is
/// acquired; answers [`Take::Running`] once committed, or how it ended.
/// The copy is recorded as `supplier`'s.
async fn take(
    state: &AppState,
    library: &LibraryStore,
    session: &UploadSession,
    offer: &[OfferedFile],
    files_dir: &Path,
    supplier: CopySupplier,
) -> Take {
    let copies = StagedCopies {
        dir: staging_dir(files_dir, &session.upload_id),
        files: offer.to_vec(),
        supplier,
    };
    let offered_pdf = offer.iter().any(|file| file.role == CopyRole::Pdf);
    // A catalog offer runs for no job (its job id names the kind), and its
    // files are recorded under the offer, so they stay known as the
    // branch's delivery.
    let taking_for = if session.is_catalog() {
        crate::jobs::TakeFor::Catalog(AcquireWriter::for_offer(&session.upload_id))
    } else {
        crate::jobs::TakeFor::Job(&session.job_id)
    };
    let taken = crate::hooks::take_offered_copy(
        state,
        library,
        &session.upload_id,
        &session.holding_id,
        taking_for,
        Arc::new(copies),
        offered_pdf,
    )
    .await
    .map(|_| ());
    // A catalog title the library already holds (the branch changed the
    // files of a title it delivered before) is not taken again: the
    // library keeps its own copy, and the commit records the new manifest
    // as delivered, so the branch does not offer it on every pass.
    let taken = match taken {
        Err(crate::jobs::TakeRefused::EditionAcquired) if session.is_catalog() => {
            tracing::info!(upload_id = %session.upload_id, holding_id = %session.holding_id, "the library already holds this shared title; recording the branch's files as delivered");
            Ok(())
        }
        other => other,
    };
    if let Err(refusal) = taken {
        match refusal {
            crate::jobs::TakeRefused::FenceLost => return Take::Lost,
            // The acquire took the copy before it failed: the branch's store
            // download counts toward its pace as a committed offer's does.
            crate::jobs::TakeRefused::Failed if !session.is_catalog() => {
                if let Err(err) = record_offer_download(library, &session.upload_id).await {
                    tracing::warn!(upload_id = %session.upload_id, error = %err, "could not record a failed take's download");
                }
            }
            // A catalog title whose copy could not be taken is not asked
            // for again for a day, unless the branch's manifest changes.
            crate::jobs::TakeRefused::NotTaken | crate::jobs::TakeRefused::Failed
                if session.is_catalog() =>
            {
                // The offer is aborted first: a refusal is not recorded
                // beside an open offer.
                super::uploads::abort_and_discard(state, library, &session.upload_id).await;
                // Against the manifest this offer was granted for: a
                // holding that moved on since is not refused.
                let refused = match session.catalog_digest.as_deref() {
                    Some(digest) => {
                        refuse_catalog_title(library, &session.holding_id, digest).await
                    }
                    None => Ok(()),
                };
                if let Err(err) = refused {
                    tracing::warn!(upload_id = %session.upload_id, error = %err, "could not record a catalog title the library could not take");
                }
            }
            crate::jobs::TakeRefused::Failed
            | crate::jobs::TakeRefused::UnknownTitle
            | crate::jobs::TakeRefused::NoDestination
            | crate::jobs::TakeRefused::NotTaken
            // Not the copy's fault: a later pass offers it again.
            | crate::jobs::TakeRefused::NoRoom
            | crate::jobs::TakeRefused::EditionAcquired
            | crate::jobs::TakeRefused::EditionChanged => {}
        }
        return Take::Refused(refusal.reason());
    }
    // The acquire already took the copy: a commit that fails is retried a
    // few times rather than dropping the take (it records the pace ledger
    // too), and never runs the acquire again.
    let mut committed = commit_copy_offer(library, &session.upload_id).await;
    for _ in 0..COMMIT_RETRIES {
        if committed.is_ok() {
            break;
        }
        tokio::time::sleep(COMMIT_RETRY_DELAY).await;
        committed = commit_copy_offer(library, &session.upload_id).await;
    }
    match committed {
        Ok(UploadCommit::Committed) => {
            tracing::info!(
                upload_id = %session.upload_id,
                job_id = %session.job_id,
                holding_id = %session.holding_id,
                files = offer.len(),
                "took a host's offered copy into the library"
            );
            Take::Running
        }
        Ok(UploadCommit::Lost) => {
            tracing::warn!(upload_id = %session.upload_id, job_id = %session.job_id, "the job's fence was lost while the library took an offered copy; the title stays acquired");
            Take::Lost
        }
        Ok(UploadCommit::Refused(reason)) => Take::Refused(reason),
        Err(err) => {
            tracing::warn!(upload_id = %session.upload_id, error = %err, "could not commit an offered copy the library took");
            Take::Refused("commit_failed")
        }
    }
}

/// The files a branch offered of one title, kept aside on this node, handed
/// to the library's own acquire of that title as a library copy.
#[doc(hidden)]
pub struct StagedCopies {
    /// The offer's staging folder ([`staging_dir`]).
    dir: PathBuf,
    /// What each staged file is, in upload order.
    files: Vec<OfferedFile>,
    /// The branch that sent them.
    supplier: CopySupplier,
}

#[cfg(any(test, feature = "test-support"))]
impl StagedCopies {
    /// A staging folder holding no offered files, for tests that drive a
    /// take directly.
    pub fn empty(dir: PathBuf) -> Self {
        Self {
            dir,
            files: Vec::new(),
            supplier: CopySupplier {
                node_id: "test-branch".into(),
                user_id: None,
            },
        }
    }
}

#[async_trait::async_trait]
impl LibraryCopies for StagedCopies {
    async fn copy_of(&self, listing: LibraryCopyListing<'_>) -> Option<Box<dyn LibraryCopy>> {
        Some(Box::new(StagedCopy {
            dir: self.dir.clone(),
            // The branch downloaded the copy for this very title, from its
            // own store, so it stands for that store's download; where the
            // audio came from stays on its probe.
            store: listing.store.to_string(),
            probe: primary_probe(&self.files),
            supplier: self.supplier.clone(),
            listed: self
                .files
                .iter()
                .map(|file| listed(&file.as_copy_file()))
                .collect(),
            chapters: self
                .files
                .iter()
                .flat_map(|file| &file.chapters)
                .map(|chapter| (chapter.title.clone(), chapter.start_ms))
                .collect(),
        }))
    }
}

/// What the offer says of its primary audio, as the pipeline compares
/// copies: the file's average bitrate, the measure this install's own
/// probe of a download uses too.
fn primary_probe(files: &[OfferedFile]) -> FileProbe {
    let primary = files.iter().find(|file| file.role == CopyRole::Audio);
    let probe = primary.and_then(|file| file.probe.as_ref());
    FileProbe {
        content_type: primary
            .and_then(|file| file.content_type.clone())
            .unwrap_or_default(),
        bitrate_kbps: probe.and_then(|probe| probe.bitrate_kbps),
        lossless: probe.is_some_and(|probe| probe.lossless),
        source_store: probe.and_then(|probe| probe.source_store.clone()),
    }
}

/// One offered copy as the acquire pipeline takes it.
struct StagedCopy {
    /// The offer's staging folder.
    dir: PathBuf,
    /// The store the copy stands for: the title's own.
    store: String,
    /// What the offer says of the primary audio.
    probe: FileProbe,
    /// The branch that offered it.
    supplier: CopySupplier,
    /// The offer's files as the pipeline lists them.
    listed: Vec<LibraryCopyFile>,
    /// The chapters the offer says its store listed, as (title, start in
    /// milliseconds); checked when the offer was
    /// ([`bookclerk_node_proto::offered_chapters_problem`]).
    chapters: Vec<(String, u64)>,
}

#[async_trait::async_trait]
impl LibraryCopy for StagedCopy {
    fn source_store(&self) -> Option<&str> {
        Some(&self.store)
    }

    fn probe(&self) -> FileProbe {
        self.probe.clone()
    }

    fn supplier(&self) -> Option<CopySupplier> {
        Some(self.supplier.clone())
    }

    fn files(&self) -> &[LibraryCopyFile] {
        &self.listed
    }

    fn stands_without_record(&self) -> bool {
        // The offer is the title's only delivery: its take asks no store.
        true
    }

    fn store_chapters(&self) -> &[(String, u64)] {
        &self.chapters
    }

    async fn fetch_file(&self, index: usize, dest: &Path) -> Result<(), LibraryCopyError> {
        if index >= self.listed.len() {
            return Err("no such offered file".into());
        }
        let from = self.dir.join(index.to_string());
        // Moved: the copy is on disk once, also when the staging folder is
        // on another filesystem than the scratch cache.
        match tokio::fs::rename(&from, dest).await {
            Err(err) if err.kind() == std::io::ErrorKind::CrossesDevices => {
                let dest = dest.to_path_buf();
                bookclerk_config::task::spawn_blocking(move || move_by_pieces(&from, &dest))
                    .await??;
                Ok(())
            }
            moved => Ok(moved?),
        }
    }

    async fn only_wanted(&self, indexes: &[usize]) -> Result<(), LibraryCopyError> {
        // The files' room moved to the acquire's work directory with them,
        // so one that stays behind (a PDF nobody keeps) goes now.
        for index in (0..self.listed.len()).filter(|index| !indexes.contains(index)) {
            match tokio::fs::remove_file(self.dir.join(index.to_string())).await {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
                _ => {}
            }
        }
        Ok(())
    }

    async fn taken(&self) -> Result<(), LibraryCopyError> {
        // The library is the copy's home: the acquire's own records name the
        // branch that sent it ([`LibraryCopy::supplier`]).
        Ok(())
    }
}

/// Bytes [`move_by_pieces`] holds twice at most.
const MOVE_PIECE_BYTES: u64 = 8 * 1024 * 1024;

/// Moves the file `from` to `to` on another filesystem without holding it
/// twice: its last piece is copied and cut off, then the one before it, and
/// so on. The scratch quota counts the file once, so a whole second copy
/// would pass it.
///
/// A move cut short leaves neither file whole, as a restart does after a
/// rename: the branch offers the title again.
///
/// # Errors
///
/// Returns the I/O error that ended the move.
fn move_by_pieces(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::io::{copy, Read, Seek, SeekFrom};
    let mut source = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(from)?;
    let mut target = std::fs::File::create(to)?;
    let mut left = source.metadata()?.len();
    target.set_len(left)?;
    while left > 0 {
        let piece = left.min(MOVE_PIECE_BYTES);
        let start = left - piece;
        source.seek(SeekFrom::Start(start))?;
        target.seek(SeekFrom::Start(start))?;
        if copy(&mut (&mut source).take(piece), &mut target)? != piece {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        source.set_len(start)?;
        left = start;
    }
    drop(source);
    std::fs::remove_file(from)
}

/// A granted file as the acquire pipeline lists it.
#[doc(hidden)]
pub fn listed(file: &bookclerk_node_proto::CopyFile) -> LibraryCopyFile {
    LibraryCopyFile {
        name: file.name.clone(),
        role: match file.role {
            CopyRole::Audio => FileRole::Audio,
            CopyRole::Part => FileRole::Part,
            CopyRole::Chapter => FileRole::Chapter,
            CopyRole::Pdf => FileRole::Pdf,
            CopyRole::Cover => FileRole::Cover,
            CopyRole::Sidecar => FileRole::Sidecar,
            CopyRole::Transcript => FileRole::Transcript,
            CopyRole::Epub => FileRole::Epub,
        },
        size: file.size,
        track: file.track,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An offer of one audio file and a cover.
    fn offer() -> Vec<OfferedFile> {
        vec![
            OfferedFile {
                name: "Title.m4b".into(),
                role: CopyRole::Audio,
                size: 4,
                sha256: "0".repeat(64),
                content_type: Some("audio/mp4".into()),
                probe: Some(bookclerk_node_proto::UploadProbe {
                    bitrate_kbps: Some(125),
                    lossless: false,
                    source_store: Some("audible".into()),
                    streams: Vec::new(),
                }),
                track: Some(1),
                chapters: Vec::new(),
            },
            OfferedFile {
                name: "Title.jpg".into(),
                role: CopyRole::Cover,
                size: 3,
                sha256: "1".repeat(64),
                content_type: None,
                probe: None,
                track: None,
                chapters: Vec::new(),
            },
        ]
    }

    /// A commit that finds the files gone answers for the take that moved
    /// them, whether it still runs or has ended.
    #[test]
    fn a_known_take_answers_for_its_missing_files() {
        let status = |take: Take| {
            let id = format!("known-{take:?}");
            takes().insert(id.clone(), (take, Instant::now()));
            let status = known_take(&id).map(|answer| answer.status());
            takes().remove(&id);
            status
        };
        assert_eq!(status(Take::Running), Some(StatusCode::ACCEPTED));
        assert_eq!(status(Take::Refused("x")), Some(StatusCode::ACCEPTED));
        assert_eq!(status(Take::Lost), Some(StatusCode::ACCEPTED));
        assert_eq!(status(Take::Committed), Some(StatusCode::OK));
        assert!(known_take("never-started").is_none());
    }

    /// A file moved between filesystems arrives whole, whatever its size
    /// is against the piece it is moved in.
    #[test]
    fn a_file_moved_by_pieces_arrives_whole() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        for size in [0, 5, MOVE_PIECE_BYTES, 2 * MOVE_PIECE_BYTES + 3] {
            let bytes: Vec<u8> = (0..size).map(|at| (at % 251) as u8).collect();
            std::fs::write(&from, &bytes).expect("write");
            move_by_pieces(&from, &to).expect("move");
            assert!(std::fs::read(&to).expect("read") == bytes, "{size} bytes");
            assert!(!from.exists());
        }
    }

    /// Files the acquire does not ask for leave the staging folder, since
    /// their room went with the others.
    #[tokio::test]
    async fn files_nobody_wants_are_deleted() {
        let dir = tempfile::tempdir().expect("tempdir");
        for index in ["0", "1"] {
            std::fs::write(dir.path().join(index), b"x").expect("write");
        }
        let copy = StagedCopy {
            dir: dir.path().to_path_buf(),
            store: "audible".into(),
            probe: primary_probe(&offer()),
            supplier: CopySupplier {
                node_id: "den".into(),
                user_id: None,
            },
            listed: offer()
                .iter()
                .map(|file| listed(&file.as_copy_file()))
                .collect(),
            chapters: Vec::new(),
        };
        copy.only_wanted(&[0]).await.expect("deleted");
        assert!(dir.path().join("0").exists());
        assert!(!dir.path().join("1").exists());
        copy.only_wanted(&[0])
            .await
            .expect("nothing left to delete");
    }

    /// The staged copy lists the offer's files and serves each from its
    /// staging folder, standing for the title's own store.
    #[tokio::test]
    async fn a_staged_copy_serves_the_offered_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let files_dir = dir.path();
        let staging = staging_dir(files_dir, "u-1");
        tokio::fs::create_dir_all(&staging).await.expect("mkdir");
        tokio::fs::write(staged_file(files_dir, "u-1", 0), b"aaaa")
            .await
            .expect("write");
        tokio::fs::write(staged_file(files_dir, "u-1", 1), b"jpg")
            .await
            .expect("write");
        let mut files = offer();
        files[0].chapters = vec![bookclerk_node_proto::OfferedChapter {
            title: "Opening".into(),
            start_ms: 0,
        }];
        let copies = StagedCopies {
            dir: staging,
            files,
            supplier: CopySupplier {
                node_id: "den".into(),
                user_id: Some(4),
            },
        };
        let copy = copies
            .copy_of(LibraryCopyListing {
                store: "audible",
                plugin_key: "audible",
                account_id: "a",
                marketplace: "us",
                product_id: "B0",
                languages: &[],
            })
            .await
            .expect("a copy");
        assert_eq!(copy.source_store(), Some("audible"));
        assert_eq!(copy.probe().bitrate_kbps, Some(125));
        let supplier = copy.supplier().expect("the branch that sent it");
        assert_eq!(
            (supplier.node_id.as_str(), supplier.user_id),
            ("den", Some(4))
        );
        assert_eq!(copy.files().len(), 2);
        assert_eq!(copy.files()[0].track, Some(1));
        assert_eq!(copy.store_chapters(), [("Opening".to_string(), 0)]);
        // Its take asks no store, so it waits for no catalog record.
        assert!(copy.stands_without_record());
        let out = dir.path().join("taken.m4b");
        copy.fetch_file(0, &out).await.expect("fetch");
        assert_eq!(tokio::fs::read(&out).await.expect("read"), b"aaaa");
        assert!(
            !staged_file(files_dir, "u-1", 0).exists(),
            "the file is moved, not copied"
        );
        assert!(copy.fetch_file(0, &out).await.is_err());
        assert!(copy.fetch_file(2, &out).await.is_err());
        assert!(copy.taken().await.is_ok());
        let library = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("library"),
        );
        library
            .reserve_job_temp_path(
                "u-1",
                &staging_dir(files_dir, "u-1").to_string_lossy(),
                7,
                7,
            )
            .await
            .expect("reserve");
        assert!(discard_staged(&library, files_dir, "u-1").await);
        assert!(!staging_dir(files_dir, "u-1").exists());
        assert_eq!(library.reserved_temp_bytes().await.expect("read"), 0);
        assert!(discard_staged(&library, files_dir, "u-1").await);
    }
}
