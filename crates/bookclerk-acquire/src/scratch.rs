//! The scratch quota every acquire of an install shares.
//!
//! `jobs.temp_quota_bytes` bounds what all acquires hold in scratch
//! together. The ledger is the library's `job_temp_paths` table: one row per
//! scratch folder, owned by a job (or by the upload of a branch's offer,
//! whose files wait in a staging folder), with the bytes reserved for it.
//! A reservation is made in one atomic operation against the sum of all
//! rows, so acquires that run at the same time cannot take the same room
//! twice.
//!
//! Folders that hold downloads between two attempts at a title belong to no
//! running job. They are counted at their size on disk while no row names
//! them.
//!
//! An acquire without a job has no rows: its room is what the scratch
//! folders on disk leave, measured again each time it asks for more.

use std::path::{Path, PathBuf};

use bookclerk_library::LibraryStore;
use bookclerk_source::{ScratchBudget, ScratchDenied};
use tokio::sync::Mutex;

use crate::pipeline::{counted_in_scratch, dir_size, scratch_usage, RESUME_ROOT};

/// How far past what was asked for a lease reserves when there is room, so
/// a growing download asks the library once per this many bytes.
const LEASE_AHEAD_BYTES: u64 = 64 * 1024 * 1024;

/// Bytes used beside the folder `path` of `owner`: every other reservation,
/// and the resume folders under `cache_dir` that no reservation names.
///
/// # Arguments
///
/// * `library` - Holds the reservations.
/// * `cache_dir` - The download cache root.
/// * `owner` - The job or upload `path` belongs to.
/// * `path` - The folder left out.
///
/// # Errors
///
/// Returns the library's error when the reservations cannot be read.
pub(crate) async fn used_beside(
    library: &LibraryStore,
    cache_dir: &Path,
    owner: &str,
    path: &Path,
) -> bookclerk_library::Result<Used> {
    let rows = library.list_all_job_temp_paths().await?;
    let named = path.to_string_lossy();
    let mut used = Used::default();
    for row in &rows {
        if row.job_id == owner && row.path == named {
            used.own = row.reserved_bytes;
        } else {
            used.reserved = used.reserved.saturating_add(row.reserved_bytes);
        }
    }
    let Ok(mut entries) = tokio::fs::read_dir(cache_dir.join(RESUME_ROOT)).await else {
        return Ok(used);
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let folder = entry.path();
        if folder == path || rows.iter().any(|row| Path::new(&row.path) == folder) {
            continue;
        }
        used.unreserved = used.unreserved.saturating_add(dir_size(&folder).await);
    }
    Ok(used)
}

/// What [`used_beside`] found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Used {
    /// Bytes reserved for the folder itself.
    pub(crate) own: u64,
    /// Bytes reserved for every other folder.
    pub(crate) reserved: u64,
    /// Bytes on disk in resume folders no reservation names.
    pub(crate) unreserved: u64,
}

impl Used {
    /// Bytes everything but the folder itself uses.
    pub(crate) fn others(self) -> u64 {
        self.reserved.saturating_add(self.unreserved)
    }
}

/// Reserves `bytes` for the folder `path` of `owner`, in place of what it
/// had, when they fit the quota beside everything else.
///
/// # Arguments
///
/// * `library` - Holds the reservations.
/// * `cache_dir` - The download cache root, whose unreserved resume folders
///   count too.
/// * `owner` - The job, or the upload of a branch's offer, that owns `path`.
/// * `path` - The scratch folder.
/// * `bytes` - Bytes the folder may hold.
/// * `quota` - `jobs.temp_quota_bytes`.
///
/// # Errors
///
/// [`ScratchDenied::Full`] when they do not fit, leaving the reservation as
/// it was, and [`ScratchDenied::Unknown`] when the library cannot be asked.
pub async fn reserve_scratch(
    library: &LibraryStore,
    cache_dir: &Path,
    owner: &str,
    path: &Path,
    bytes: u64,
    quota: u64,
) -> Result<(), ScratchDenied> {
    let unknown = |err: bookclerk_library::LibraryError| ScratchDenied::Unknown(err.to_string());
    let used = used_beside(library, cache_dir, owner, path)
        .await
        .map_err(unknown)?;
    let full = |used: Used| ScratchDenied::Full {
        limit: quota.saturating_sub(used.others()),
        needed: bytes,
    };
    if bytes > quota.saturating_sub(used.others()) {
        return Err(full(used));
    }
    let reserved = library
        .reserve_job_temp_path(
            owner,
            &path.to_string_lossy(),
            bytes,
            quota.saturating_sub(used.unreserved),
        )
        .await;
    let Err(err) = reserved else { return Ok(()) };
    // Another acquire may have taken the room since it was read.
    let now = used_beside(library, cache_dir, owner, path)
        .await
        .map_err(unknown)?;
    if bytes > quota.saturating_sub(now.others()) {
        return Err(full(now));
    }
    Err(unknown(err))
}

/// Reserves `bytes` for the folder `path` where the files of a branch's
/// offer `owner` wait for their take, leaving the work under way room to
/// finish.
///
/// An acquire holds more than its download while it packages, and waiting
/// files can hold their room for as long as a slow branch uploads. So an
/// offer is granted only while everything together stays within half the
/// quota, or when nothing else reserves any of it: one copy larger than that
/// half can still be taken by itself.
///
/// # Arguments
///
/// As [`reserve_scratch`].
///
/// # Errors
///
/// As [`reserve_scratch`]; [`ScratchDenied::Full`] also when the offer would
/// leave the work under way too little.
pub async fn reserve_offer_scratch(
    library: &LibraryStore,
    cache_dir: &Path,
    owner: &str,
    path: &Path,
    bytes: u64,
    quota: u64,
) -> Result<(), ScratchDenied> {
    let used = used_beside(library, cache_dir, owner, path)
        .await
        .map_err(|err| ScratchDenied::Unknown(err.to_string()))?;
    let limit = (quota / 2).saturating_sub(used.others());
    if used.reserved > 0 && bytes > limit {
        return Err(ScratchDenied::Full {
            limit,
            needed: bytes,
        });
    }
    reserve_scratch(library, cache_dir, owner, path, bytes, quota).await
}

/// Moves the reservation of files that are about to be moved from folder
/// `from` into folder `to`.
///
/// The new reservation is made before the old one goes, so no other acquire
/// can take the room between the two; until then the bytes count twice,
/// which can only refuse others for that moment. The files were counted
/// already, so the quota is not checked.
///
/// # Arguments
///
/// * `library` - Holds the reservations.
/// * `from` - The owner and folder the files leave; its reservation goes.
/// * `to` - The owner and folder they move to; it is given `bytes` beside
///   what it had.
/// * `bytes` - Bytes the files take.
///
/// # Errors
///
/// Returns the library's error when a write fails.
pub async fn move_scratch(
    library: &LibraryStore,
    from: (&str, &Path),
    to: (&str, &Path),
    bytes: u64,
) -> bookclerk_library::Result<()> {
    let named = to.1.to_string_lossy();
    let had = library
        .list_job_temp_paths(to.0)
        .await?
        .into_iter()
        .find(|row| row.path == named)
        .map_or(0, |row| row.reserved_bytes);
    library
        .reserve_job_temp_path(to.0, &named, had.saturating_add(bytes), u64::MAX)
        .await?;
    library
        .unregister_job_temp_path(from.0, &from.1.to_string_lossy())
        .await
}

/// One scratch folder's share of the quota, growing with what the folder
/// holds.
#[derive(Clone)]
pub(crate) struct ScratchLease {
    /// Holds the reservations.
    library: LibraryStore,
    /// The download cache root.
    cache_dir: PathBuf,
    /// The job the folder belongs to; `None` for an acquire without one.
    job_id: Option<String>,
    /// The folder.
    path: PathBuf,
    /// `jobs.temp_quota_bytes`.
    quota: u64,
    /// What the folder may hold now; shared by every clone.
    granted: std::sync::Arc<Mutex<Granted>>,
}

/// What a [`ScratchLease`] holds.
#[derive(Debug, Clone, Copy)]
enum Granted {
    /// The folder may hold this many bytes.
    Open(u64),
    /// The lease ended: nothing more is reserved, so a fetch that is still
    /// stopping cannot bring the reservation back.
    Closed,
}

impl std::fmt::Debug for ScratchLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScratchLease")
            .field("path", &self.path)
            .field("job_id", &self.job_id)
            .field("quota", &self.quota)
            .finish_non_exhaustive()
    }
}

impl ScratchLease {
    /// A lease of the folder `path`, starting from nothing granted: the
    /// first [`ScratchBudget::cover`] reads what is reserved.
    ///
    /// # Arguments
    ///
    /// * `library` - Holds the reservations.
    /// * `cache_dir` - The download cache root.
    /// * `job_id` - The job the folder belongs to, if any.
    /// * `path` - The folder.
    /// * `quota` - `jobs.temp_quota_bytes`.
    pub(crate) fn new(
        library: &LibraryStore,
        cache_dir: &Path,
        job_id: Option<&str>,
        path: &Path,
        quota: u64,
    ) -> Self {
        Self {
            library: library.clone(),
            cache_dir: cache_dir.to_path_buf(),
            job_id: job_id.map(str::to_owned),
            path: path.to_path_buf(),
            quota,
            granted: std::sync::Arc::new(Mutex::new(Granted::Open(0))),
        }
    }

    /// Bytes the folder may hold beside everything else, whatever is
    /// reserved for it now.
    ///
    /// # Errors
    ///
    /// [`ScratchDenied::Unknown`] when the reservations cannot be read.
    async fn limit(&self) -> Result<u64, ScratchDenied> {
        let others = match self.job_id.as_deref() {
            Some(job_id) => used_beside(&self.library, &self.cache_dir, job_id, &self.path)
                .await
                .map_err(|err| ScratchDenied::Unknown(err.to_string()))?
                .others(),
            None => {
                let own = if counted_in_scratch(&self.cache_dir, &self.path) {
                    dir_size(&self.path).await
                } else {
                    0
                };
                scratch_usage(&self.cache_dir).await.saturating_sub(own)
            }
        };
        Ok(self.quota.saturating_sub(others))
    }

    /// Makes sure the folder may take `bytes` beside what it holds.
    ///
    /// # Errors
    ///
    /// As [`ScratchBudget::cover`].
    pub(crate) async fn cover_more(&self, bytes: u64) -> Result<(), ScratchDenied> {
        self.cover(dir_size(&self.path).await.saturating_add(bytes))
            .await
    }

    /// Reserves exactly `bytes` for the folder, in place of what it had.
    /// The lease's own count of what is granted is left as it is.
    ///
    /// # Errors
    ///
    /// As [`reserve_scratch`].
    pub(crate) async fn reserve(&self, bytes: u64) -> Result<(), ScratchDenied> {
        if let Some(job_id) = self.job_id.as_deref() {
            return reserve_scratch(
                &self.library,
                &self.cache_dir,
                job_id,
                &self.path,
                bytes,
                self.quota,
            )
            .await;
        }
        let limit = self.limit().await?;
        if bytes > limit {
            return Err(ScratchDenied::Full {
                limit,
                needed: bytes,
            });
        }
        Ok(())
    }

    /// Gives back what the folder does not use: the reservation becomes the
    /// folder's size on disk.
    pub(crate) async fn settle(&self) {
        let mut granted = self.granted.lock().await;
        if matches!(*granted, Granted::Closed) {
            return;
        }
        let held = dir_size(&self.path).await;
        if let Some(job_id) = self.job_id.as_deref() {
            // What is on disk is on disk: never refused.
            let settled = self
                .library
                .reserve_job_temp_path(job_id, &self.path.to_string_lossy(), held, u64::MAX)
                .await;
            if let Err(err) = settled {
                tracing::warn!(path = %self.path.display(), error = %err, "could not give back unused scratch");
                return;
            }
        }
        *granted = Granted::Open(held);
    }

    /// Ends the lease and drops the reservation. What is left in the folder
    /// counts at its size on disk from here on, when it is a resume folder.
    pub(crate) async fn close(&self) {
        let mut granted = self.granted.lock().await;
        *granted = Granted::Closed;
        if let Some(job_id) = self.job_id.as_deref() {
            release_scratch(&self.library, job_id, &self.path).await;
        }
    }
}

/// Drops the reservation of folder `path` of `owner`; a failure is logged,
/// and the scratch sweep drops it once its owner is done.
pub async fn release_scratch(library: &LibraryStore, owner: &str, path: &Path) {
    if let Err(err) = library
        .unregister_job_temp_path(owner, &path.to_string_lossy())
        .await
    {
        tracing::warn!(path = %path.display(), error = %err, "could not release scratch");
    }
}

#[async_trait::async_trait]
impl ScratchBudget for ScratchLease {
    async fn cover(&self, bytes: u64) -> Result<(), ScratchDenied> {
        let mut granted = self.granted.lock().await;
        let have = match *granted {
            Granted::Open(have) => have,
            Granted::Closed => {
                return Err(ScratchDenied::Unknown("the acquire ended".into()));
            }
        };
        if bytes <= have {
            return Ok(());
        }
        // A little ahead when there is room, exactly what is asked for when
        // there is not.
        let ahead = bytes.saturating_add(LEASE_AHEAD_BYTES).min(self.quota);
        let covered = match self.reserve(ahead.max(bytes)).await {
            Ok(()) => ahead.max(bytes),
            Err(ScratchDenied::Full { .. }) => {
                self.reserve(bytes).await?;
                bytes
            }
            Err(err) => return Err(err),
        };
        *granted = Granted::Open(covered);
        Ok(())
    }

    async fn cover_up_to(&self, bytes: u64) -> Result<u64, ScratchDenied> {
        let mut granted = self.granted.lock().await;
        let have = match *granted {
            Granted::Open(have) => have,
            Granted::Closed => {
                return Err(ScratchDenied::Unknown("the acquire ended".into()));
            }
        };
        if bytes <= have {
            return Ok(have);
        }
        let limit = self.limit().await?.min(bytes).max(have);
        match self.reserve(limit).await {
            Ok(()) => {
                *granted = Granted::Open(limit);
                Ok(limit)
            }
            // Taken by another acquire since: what was granted stays.
            Err(ScratchDenied::Full { .. }) => Ok(have),
            Err(err) => Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::tests::{job_id, test_store};

    /// A sparse file of `len` bytes at `path`, with its folder.
    fn sized(path: &Path, len: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(path).unwrap().set_len(len).unwrap();
    }

    /// The bytes every row reserves together.
    async fn reserved(library: &LibraryStore) -> u64 {
        library.reserved_temp_bytes().await.unwrap()
    }

    #[tokio::test]
    async fn two_leases_never_pass_the_quota_together() {
        let library = test_store().await;
        let id = job_id(&library).await;
        let tmp = tempfile::tempdir().unwrap();
        let quota = 3 * LEASE_AHEAD_BYTES;
        let lease = |name: &str| {
            ScratchLease::new(
                &library,
                tmp.path(),
                Some(&id),
                &tmp.path().join(RESUME_ROOT).join(name),
                quota,
            )
        };
        let (a, b) = (lease("a"), lease("b"));

        // Each asks for a little and gets it with room ahead.
        a.cover(1).await.unwrap();
        assert_eq!(reserved(&library).await, LEASE_AHEAD_BYTES + 1);
        a.cover(LEASE_AHEAD_BYTES).await.unwrap();
        assert_eq!(reserved(&library).await, LEASE_AHEAD_BYTES + 1);
        b.cover(LEASE_AHEAD_BYTES).await.unwrap();
        assert!(reserved(&library).await <= quota);

        // Near the end the exact amount still fits, and the next does not.
        let left = quota - (LEASE_AHEAD_BYTES + 1);
        b.cover(left).await.unwrap();
        assert_eq!(reserved(&library).await, quota);
        assert_eq!(
            b.cover(left + 1).await,
            Err(ScratchDenied::Full {
                limit: left,
                needed: left + 1
            })
        );
        assert_eq!(b.cover_up_to(u64::MAX).await, Ok(left));

        // What one gives back, the other can take.
        a.settle().await;
        assert_eq!(b.cover_up_to(left + 1).await, Ok(left + 1));
        assert_eq!(b.cover_up_to(1).await, Ok(left + 1), "never given back");
        assert_eq!(
            reserved(&library).await,
            left + 1,
            "nothing past what was asked for"
        );
        assert_eq!(b.cover_up_to(u64::MAX).await, Ok(quota));
        a.cover(1).await.unwrap_err();
        b.close().await;
        assert_eq!(reserved(&library).await, 0);
        assert!(matches!(b.cover(1).await, Err(ScratchDenied::Unknown(_))));
        assert!(matches!(
            b.cover_up_to(1).await,
            Err(ScratchDenied::Unknown(_))
        ));
        b.settle().await;
        assert_eq!(reserved(&library).await, 0, "a closed lease stays closed");
    }

    #[tokio::test]
    async fn a_kept_download_counts_once_reserved_or_not() {
        let library = test_store().await;
        let id = job_id(&library).await;
        let tmp = tempfile::tempdir().unwrap();
        let kept = tmp.path().join(RESUME_ROOT).join("kept");
        sized(&kept.join("whole"), 30);
        let work = tmp.path().join("acquire").join("title");
        let reserve = |bytes| reserve_scratch(&library, tmp.path(), &id, &work, bytes, 100);

        assert_eq!(
            reserve(71).await,
            Err(ScratchDenied::Full {
                limit: 70,
                needed: 71
            })
        );
        reserve(70).await.unwrap();
        // Reserved by its own acquire, it is no longer counted on disk.
        reserve_scratch(&library, tmp.path(), &id, &kept, 30, 100)
            .await
            .unwrap();
        reserve(70).await.unwrap();
        release_scratch(&library, &id, &kept).await;
        reserve(71).await.unwrap_err();
        assert_eq!(reserved(&library).await, 70, "a refusal changes nothing");
    }

    #[tokio::test]
    async fn an_offer_leaves_room_for_the_work_under_way() {
        let library = test_store().await;
        let id = job_id(&library).await;
        let tmp = tempfile::tempdir().unwrap();
        let (one, two) = (tmp.path().join("offers/1"), tmp.path().join("offers/2"));
        let offer = |owner: &'static str, path: PathBuf, bytes| {
            let (library, cache_dir) = (library.clone(), tmp.path().to_path_buf());
            async move { reserve_offer_scratch(&library, &cache_dir, owner, &path, bytes, 100).await }
        };
        // By itself a copy may be as large as the quota.
        offer("one", one.clone(), 100).await.unwrap();
        release_scratch(&library, "one", &one).await;

        // Beside other work, all of it stays within half.
        offer("one", one.clone(), 30).await.unwrap();
        assert_eq!(
            offer("two", two.clone(), 21).await,
            Err(ScratchDenied::Full {
                limit: 20,
                needed: 21
            })
        );
        offer("two", two.clone(), 20).await.unwrap();
        // An acquire still gets the other half.
        reserve_scratch(&library, tmp.path(), &id, Path::new("/work"), 50, 100)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn moved_files_take_their_reservation_along() {
        let library = test_store().await;
        let id = job_id(&library).await;
        let (from, to) = (Path::new("/offers/one"), Path::new("/acquire/title"));
        library
            .reserve_job_temp_path("upload", &from.to_string_lossy(), 40, 40)
            .await
            .unwrap();
        move_scratch(&library, ("upload", from), (&id, to), 40)
            .await
            .unwrap();
        assert_eq!(reserved(&library).await, 40);
        assert!(library
            .list_job_temp_paths("upload")
            .await
            .unwrap()
            .is_empty());
        move_scratch(&library, ("upload", from), (&id, to), 2)
            .await
            .unwrap();
        assert_eq!(reserved(&library).await, 42);
    }

    #[tokio::test]
    async fn without_a_job_the_folders_on_disk_are_the_ledger() {
        let library = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("acquire").join("title");
        sized(&work.join("a"), 10);
        sized(&tmp.path().join("acquire-pdf").join("x").join("b"), 20);
        let lease = ScratchLease::new(&library, tmp.path(), None, &work, 100);
        lease.cover_more(70).await.unwrap();
        assert_eq!(
            lease.cover_more(71).await,
            Err(ScratchDenied::Full {
                limit: 80,
                needed: 81
            })
        );
        assert_eq!(lease.cover_up_to(u64::MAX).await, Ok(80));
        assert!(format!("{lease:?}").contains("quota: 100"));
        lease.close().await;
        assert_eq!(reserved(&library).await, 0);
        let outside = ScratchLease::new(&library, tmp.path(), None, tmp.path(), 100);
        assert_eq!(outside.cover_up_to(u64::MAX).await, Ok(70));
    }
}
