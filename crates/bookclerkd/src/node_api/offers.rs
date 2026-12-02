//! The library takes a copy a branch offered through its own acquire
//! (`docs/adr/copy-sources.md`).
//!
//! | Request | Answer |
//! |---|---|
//! | `copy.offer {job_id, fence, holding_id, files}` (node socket) | `upload.granted {upload_id, sealed_token, expires_in_secs}`, `lost`, or `error {code: "refused" \| "unavailable"}` |
//! | `PUT /api/node/v1/uploads/{upload_id}/files/{n}` | as for an upload |
//! | `POST /api/node/v1/uploads/{upload_id}/commit` | 202 `taking`, then 200 `committed`, or 409 `lost` / 422 `refused` |
//!
//! A branch acquiring a title for its library offers the files of the copy
//! it made for the library's primary destination, and of each other
//! destination's own copy where the primary's would not make it
//! faithfully, each file with what it is (its role and place in the playing
//! order), its size and digest, instead of naming storage keys on the
//! library. The files stream to the upload endpoint as
//! an upload's do, resumably, but they are kept aside in a staging folder
//! on the receiving node ([`staged_file`]) rather than written to the
//! destinations.
//!
//! The commit takes them: the receiving node runs its own acquire of the
//! title ([`crate::jobs::take_offered_copy`]), whose pipeline is handed each
//! copy's staged files as a library copy ([`StagedCopies`]) and converts, names,
//! tags, writes and records them exactly as it would a store download. That
//! acquire can outlast one request, so the first commit starts it and
//! answers 202 `taking`; the branch commits again until the answer is
//! `committed` (the title is acquired here) or `refused` (with why).
//!
//! What a take is doing is kept in this process only. A node restarted
//! mid-take finds the upload still open with every file staged, and the
//! branch's next commit starts the take again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use axum::response::Response;
use bookclerk_acquire::{
    LibraryCopies, LibraryCopy, LibraryCopyError, LibraryCopyFile, LibraryCopyListing,
};
use bookclerk_library::control_plane::{
    commit_copy_offer, load_upload, record_offer_download, upload_fence_live, UploadCommit,
    UploadSession,
};
use bookclerk_library::{FileProbe, LibraryStore};
use bookclerk_node_proto::{CopyRole, OfferedFile};

use super::uploads::{abort_and_discard, answer, lost, refused, unavailable};
use crate::api::AppState;
use crate::library_link::library_copies::listed;

/// Where the files of offer `upload_id` are kept aside on this node until
/// its commit takes them.
#[must_use]
pub(crate) fn staging_dir(files_dir: &Path, upload_id: &str) -> PathBuf {
    files_dir.join("offers").join(upload_id)
}

/// Where file `index` of offer `upload_id` is kept aside.
#[must_use]
pub(crate) fn staged_file(files_dir: &Path, upload_id: &str, index: usize) -> PathBuf {
    staging_dir(files_dir, upload_id).join(index.to_string())
}

/// Deletes what offer `upload_id` kept aside here; answers true once
/// nothing of it is left (false when the folder could not be removed, so a
/// later sweep tries again).
pub(crate) async fn discard_staged(files_dir: &Path, upload_id: &str) -> bool {
    match tokio::fs::remove_dir_all(staging_dir(files_dir, upload_id)).await {
        Ok(()) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(err) => {
            tracing::warn!(upload_id, error = %err, "could not delete an offer's staged files; the next sweep retries");
            false
        }
    }
}

/// Deletes every offer staging folder on this node whose upload is no
/// longer open (committed, aborted, or gone) and whose take is not running
/// here; answers how many it deleted.
///
/// The upload sweep settles sessions by their rows, and a committed or
/// aborted offer leaves no row to sweep, so a folder left behind by a crash,
/// a failed delete, or an offer another shared node aborted is found here,
/// from the folder itself.
pub(crate) async fn sweep_orphaned_staging(library: &LibraryStore, files_dir: &Path) -> usize {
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
                if discard_staged(files_dir, &upload_id).await {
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
const TAKE_RETENTION: Duration = Duration::from_secs(60 * 60);

/// Forgets the outcomes of takes settled longer than [`TAKE_RETENTION`]
/// ago, so a branch that never commits again leaves nothing behind. A
/// running take is never forgotten.
fn evict_settled_takes() {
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

/// The holding of each take that is running, by upload id, so an
/// ordinary upload of the same title waits for it ([`offer_taking`]).
static TAKING_HOLDINGS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

/// Locks [`TAKING_HOLDINGS`]; a poisoned lock still holds whole entries.
fn taking_holdings() -> std::sync::MutexGuard<'static, HashMap<String, String>> {
    TAKING_HOLDINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether an offered copy of `holding_id` is being taken on this node.
///
/// An upload grant for that title is answered `unavailable` meanwhile, so
/// an upload (a branch that restarted and fell back, say) never writes the
/// title's destinations while a superseded offer's acquire does; once the
/// take ends, the title is acquired and the upload is not planned.
pub(crate) fn offer_taking(holding_id: &str) -> bool {
    taking_holdings().values().any(|held| held == holding_id)
}

/// Marks one running take's holding in [`TAKING_HOLDINGS`] until dropped,
/// which a take that panics does too.
pub(crate) struct HoldingTaken {
    /// The offer's upload id, the entry's key.
    upload_id: String,
}

impl HoldingTaken {
    /// Marks `holding_id` taken by the offer `upload_id`.
    pub(crate) fn mark(upload_id: &str, holding_id: &str) -> Self {
        taking_holdings().insert(upload_id.to_owned(), holding_id.to_owned());
        Self {
            upload_id: upload_id.to_owned(),
        }
    }
}

impl Drop for HoldingTaken {
    fn drop(&mut self) {
        taking_holdings().remove(&self.upload_id);
    }
}

/// Locks [`TAKES`]; a poisoned lock still holds whole entries.
fn takes() -> std::sync::MutexGuard<'static, HashMap<String, (Take, Instant)>> {
    TAKES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 202 `taking`: commit again to wait for the take.
fn taking() -> Response {
    answer(StatusCode::ACCEPTED, "taking", None, false)
}

/// The commit of offer `session` (`POST .../commit`): starts its take, or
/// answers how the take stands.
pub(super) async fn commit(
    state: &Arc<AppState>,
    library: &LibraryStore,
    session: &UploadSession,
) -> Response {
    if session.state == "committed" {
        return answer(StatusCode::OK, "committed", None, false);
    }
    // A take that ended answers once its offer is aborted; the entry stays
    // until then, so a commit racing the abort answers the same and never
    // starts another take.
    let ended = match takes().get(&session.upload_id).map(|(take, _)| *take) {
        Some(Take::Running) => return taking(),
        Some(Take::Committed) => return answer(StatusCode::OK, "committed", None, false),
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
    let Some(offer) = session.offer.clone() else {
        return refused("not_an_offer");
    };
    // Read before the take is marked running: nothing awaits between the
    // mark and the spawn, so a dropped request cannot strand the mark.
    let files_dir = state.config.read().await.paths().files_dir.clone();
    {
        let mut takes = takes();
        match takes.get(&session.upload_id).map(|(take, _)| *take) {
            Some(Take::Committed) => return answer(StatusCode::OK, "committed", None, false),
            Some(_) => return taking(),
            None => {}
        }
        takes.insert(session.upload_id.clone(), (Take::Running, Instant::now()));
    }
    let held = HoldingTaken::mark(&session.upload_id, &session.holding_id);
    let state = Arc::clone(state);
    let session = session.clone();
    let upload_id = session.upload_id.clone();
    let staged_in = files_dir.clone();
    let run = tokio::spawn(async move {
        let _held = held;
        // The take and its commit run under one admission permit, against
        // the library read under it, so a database reload cannot swap the
        // library between them (as a durable worker holds one).
        let Ok(_permit) = crate::jobs::admission_permit(&state).await else {
            tracing::warn!(upload_id = %session.upload_id, "a database reload is under way; the next commit takes the offered copy");
            takes().remove(&session.upload_id);
            return;
        };
        let library = state.library.read().await.clone();
        let outcome = match take(&state, &library, &session, &offer, &files_dir).await {
            // Committed: kept so a commit racing this one never starts a
            // second take.
            Take::Running => Take::Committed,
            ended => ended,
        };
        takes().insert(session.upload_id.clone(), (outcome, Instant::now()));
        let _ = discard_staged(&files_dir, &session.upload_id).await;
    });
    // A take that panics settles as failed, so its offer does not answer
    // `taking` until a restart and its staged files go.
    tokio::spawn(async move {
        if run.await.is_err() {
            tracing::warn!(
                upload_id,
                "the take of an offered copy ended without an outcome"
            );
            takes().insert(
                upload_id.clone(),
                (Take::Refused("take_failed"), Instant::now()),
            );
            let _ = discard_staged(&staged_in, &upload_id).await;
        }
    });
    taking()
}

/// How many more times a failed offer commit is tried after its take.
const COMMIT_RETRIES: u32 = 3;

/// How long a failed offer commit waits before it is tried again.
const COMMIT_RETRY_DELAY: Duration = Duration::from_secs(2);

/// Runs the take of offer `session` and commits the offer once the title is
/// acquired; answers [`Take::Running`] once committed, or how it ended.
async fn take(
    state: &AppState,
    library: &LibraryStore,
    session: &UploadSession,
    offer: &[OfferedFile],
    files_dir: &Path,
) -> Take {
    let copies = StagedCopies::of_offer(&staging_dir(files_dir, &session.upload_id), offer);
    if let Err(refusal) = crate::jobs::take_offered_copy(
        state,
        library,
        &session.upload_id,
        &session.holding_id,
        &session.job_id,
        copies,
    )
    .await
    {
        match refusal {
            crate::jobs::TakeRefused::FenceLost => return Take::Lost,
            // The acquire took the copy before it failed: the branch's store
            // download counts toward its pace as a committed offer's does.
            crate::jobs::TakeRefused::Failed => {
                if let Err(err) = record_offer_download(library, &session.upload_id).await {
                    tracing::warn!(upload_id = %session.upload_id, error = %err, "could not record a failed take's download");
                }
            }
            crate::jobs::TakeRefused::UnknownTitle
            | crate::jobs::TakeRefused::NoDestination
            | crate::jobs::TakeRefused::NotTaken
            | crate::jobs::TakeRefused::EditionAcquired => {}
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
        Ok(UploadCommit::Committed { .. }) => {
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

/// The files of one copy a branch offered of a title, kept aside on this
/// node, handed to the library's own acquire of that title as a library
/// copy.
pub(crate) struct StagedCopies {
    /// The offer's staging folder ([`staging_dir`]).
    dir: PathBuf,
    /// What each of this copy's files is, in upload order, with its index
    /// in the offer, which names its staged file ([`staged_file`]).
    files: Vec<IndexedFile>,
}

/// An offered file with its index in the offer, which names its staged
/// file ([`staged_file`]).
type IndexedFile = (usize, OfferedFile);

impl StagedCopies {
    /// Splits `offer`, staged in `dir`, into the copies it carries: the
    /// primary destination's first (the files that name no destination),
    /// then each destination's own, in the order its first file comes.
    pub(crate) fn of_offer(dir: &Path, offer: &[OfferedFile]) -> Vec<crate::jobs::OfferedCopy> {
        let mut groups: Vec<(Option<String>, Vec<IndexedFile>)> = vec![(None, Vec::new())];
        for (index, file) in offer.iter().enumerate() {
            let entry = (index, file.clone());
            match groups
                .iter_mut()
                .find(|(destination, _)| *destination == file.destination)
            {
                Some((_, files)) => files.push(entry),
                None => groups.push((file.destination.clone(), vec![entry])),
            }
        }
        groups
            .into_iter()
            .map(|(destination, files)| crate::jobs::OfferedCopy {
                destination,
                offered_pdf: files.iter().any(|(_, file)| file.role == CopyRole::Pdf),
                copies: Arc::new(Self {
                    dir: dir.to_path_buf(),
                    files,
                }),
            })
            .collect()
    }
}

#[cfg(test)]
impl StagedCopies {
    /// A staging folder holding no offered files, for tests that drive a
    /// take directly.
    pub(crate) fn empty(dir: PathBuf) -> Self {
        Self {
            dir,
            files: Vec::new(),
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
            probe: primary_probe(self.files.iter().map(|(_, file)| file)),
            listed: self
                .files
                .iter()
                .map(|(_, file)| listed(&file.as_copy_file()))
                .collect(),
            staged: self.files.iter().map(|(index, _)| *index).collect(),
        }))
    }
}

/// What the offer says of its primary audio, as the pipeline compares
/// copies.
fn primary_probe<'a>(mut files: impl Iterator<Item = &'a OfferedFile>) -> FileProbe {
    let primary = files.find(|file| file.role == CopyRole::Audio);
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
    /// The copy's files as the pipeline lists them.
    listed: Vec<LibraryCopyFile>,
    /// The offer index of each listed file, which names its staged file.
    staged: Vec<usize>,
}

#[async_trait::async_trait]
impl LibraryCopy for StagedCopy {
    fn source_store(&self) -> Option<&str> {
        Some(&self.store)
    }

    fn probe(&self) -> FileProbe {
        self.probe.clone()
    }

    fn files(&self) -> &[LibraryCopyFile] {
        &self.listed
    }

    async fn fetch_file(&self, index: usize, dest: &Path) -> Result<(), LibraryCopyError> {
        let Some(staged) = self.staged.get(index) else {
            return Err("no such offered file".into());
        };
        let from = self.dir.join(staged.to_string());
        // Copied, never linked: the pipeline may rewrite its file in place
        // (tags, chapters), and a take started again after a restart must
        // find the staged file as the branch sent it.
        tokio::fs::copy(&from, dest).await?;
        Ok(())
    }

    async fn taken(&self) -> Result<(), LibraryCopyError> {
        // The library is the copy's home: nothing records where it came
        // from beyond the acquire's own records.
        Ok(())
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
                }),
                track: Some(1),
                destination: None,
            },
            OfferedFile {
                name: "Title.jpg".into(),
                role: CopyRole::Cover,
                size: 3,
                sha256: "1".repeat(64),
                content_type: None,
                probe: None,
                track: None,
                destination: None,
            },
        ]
    }

    /// The listing the staged copies are asked for in these tests.
    fn listing() -> LibraryCopyListing<'static> {
        LibraryCopyListing {
            store: "audible",
            plugin_key: "audible",
            account_id: "a",
            marketplace: "us",
            product_id: "B0",
        }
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
        let copies = StagedCopies::of_offer(&staging, &offer());
        assert_eq!(copies.len(), 1);
        assert!(copies[0].destination.is_none());
        assert!(!copies[0].offered_pdf);
        let copy = copies[0].copies.copy_of(listing()).await.expect("a copy");
        assert_eq!(copy.source_store(), Some("audible"));
        assert_eq!(copy.probe().bitrate_kbps, Some(125));
        assert_eq!(copy.files().len(), 2);
        assert_eq!(copy.files()[0].track, Some(1));
        let out = dir.path().join("taken.m4b");
        copy.fetch_file(0, &out).await.expect("fetch");
        assert_eq!(tokio::fs::read(&out).await.expect("read"), b"aaaa");
        // Fetching again replaces what is there.
        copy.fetch_file(0, &out).await.expect("fetch again");
        assert!(copy.fetch_file(2, &out).await.is_err());
        assert!(copy.taken().await.is_ok());
        assert!(discard_staged(files_dir, "u-1").await);
        assert!(!staging_dir(files_dir, "u-1").exists());
        assert!(discard_staged(files_dir, "u-1").await);
    }

    /// An offer carrying a destination's own copy splits into the primary
    /// copy and that destination's, each serving its own staged files.
    #[tokio::test]
    async fn an_offer_splits_into_each_destinations_copy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let files_dir = dir.path();
        let staging = staging_dir(files_dir, "u-2");
        tokio::fs::create_dir_all(&staging).await.expect("mkdir");
        for (index, body) in [&b"m4b"[..], b"jpg", b"mp3", b"pdf"].iter().enumerate() {
            tokio::fs::write(staged_file(files_dir, "u-2", index), body)
                .await
                .expect("write");
        }
        let mut files = offer();
        files.push(OfferedFile {
            name: "Title.mp3".into(),
            role: CopyRole::Audio,
            size: 3,
            sha256: "2".repeat(64),
            content_type: Some("audio/mpeg".into()),
            probe: Some(bookclerk_node_proto::UploadProbe {
                bitrate_kbps: Some(64),
                lossless: false,
                source_store: Some("audible".into()),
            }),
            track: Some(1),
            destination: Some("mp3-out".into()),
        });
        files.push(OfferedFile {
            name: "Title.pdf".into(),
            role: CopyRole::Pdf,
            size: 3,
            sha256: "3".repeat(64),
            content_type: None,
            probe: None,
            track: None,
            destination: Some("mp3-out".into()),
        });
        let copies = StagedCopies::of_offer(&staging, &files);
        assert_eq!(copies.len(), 2);
        assert!(copies[0].destination.is_none());
        assert!(!copies[0].offered_pdf);
        assert_eq!(copies[1].destination.as_deref(), Some("mp3-out"));
        assert!(copies[1].offered_pdf);
        let main = copies[0].copies.copy_of(listing()).await.expect("main");
        assert_eq!(main.files().len(), 2);
        assert_eq!(main.probe().bitrate_kbps, Some(125));
        let own = copies[1].copies.copy_of(listing()).await.expect("own");
        assert_eq!(own.files().len(), 2);
        assert_eq!(own.probe().bitrate_kbps, Some(64));
        assert_eq!(own.probe().content_type, "audio/mpeg");
        let out = dir.path().join("out");
        own.fetch_file(0, &out).await.expect("fetch");
        assert_eq!(tokio::fs::read(&out).await.expect("read"), b"mp3");
        own.fetch_file(1, &out).await.expect("fetch pdf");
        assert_eq!(tokio::fs::read(&out).await.expect("read"), b"pdf");
        assert!(own.fetch_file(2, &out).await.is_err());
    }
}
