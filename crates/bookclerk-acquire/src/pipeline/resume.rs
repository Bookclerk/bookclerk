//! What an ended job leaves half downloaded: the next job for the title
//! takes it over, and any other acquire that is short of scratch frees it.
//!
//! A job's own attempts, before and after a restart of the host, find
//! their files in the job's resume folder ([`super::resume_dir_for`]). A
//! job that failed for good, was cancelled, or ended with some of its
//! titles failed leaves that folder behind, and a later acquire of the
//! title is another job.

use std::path::{Path, PathBuf};

use bookclerk_library::LibraryStore;

use super::{
    dir_size, release_scratch, remaining_temp_budget_beside, remove_resume_dir, resume_dir_for,
    resume_dir_touched, status_key, AcquireRequest, RESUME_MAX_AGE, RESUME_ROOT,
};
use crate::error::Result;

/// How an acquire job's id begins; a UUID follows.
const ACQUIRE_JOB_PREFIX: &str = "acquire-";

/// A resume folder whose job has ended.
struct EndedResumeDir {
    /// The folder.
    path: PathBuf,
    /// The scratch key of its title ([`status_key`]).
    title: String,
    /// The job that filled it.
    job_id: String,
    /// When anything in it last changed.
    touched: Option<std::time::SystemTime>,
}

/// The title's scratch key and the acquire job that `name`, a resume
/// folder's name, was made of ([`super::resume_dir_of`]).
///
/// # Returns
///
/// `None` for a folder that names no acquire job: one filled without a
/// job, or for a branch's upload.
fn owner_of(name: &str) -> Option<(&str, &str)> {
    let at = name.rfind(&format!("-{ACQUIRE_JOB_PREFIX}"))?;
    let (title, job_id) = (name.get(..at)?, name.get(at + 1..)?);
    let id = job_id.strip_prefix(ACQUIRE_JOB_PREFIX)?;
    (!title.is_empty() && uuid::Uuid::try_parse(id).is_ok()).then_some((title, job_id))
}

/// The resume folders under `cache_dir` whose jobs have ended, the one
/// changed last first.
///
/// A folder whose job the library no longer knows is left to its age
/// limit: nothing says that its work is over.
///
/// # Errors
///
/// Returns the library error when a job cannot be read.
async fn ended_resume_dirs(
    library: &LibraryStore,
    cache_dir: &Path,
) -> Result<Vec<EndedResumeDir>> {
    let mut ended = Vec::new();
    let Ok(mut entries) = tokio::fs::read_dir(cache_dir.join(RESUME_ROOT)).await else {
        return Ok(ended);
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        let Some((title, job_id)) = name.to_str().and_then(owner_of) else {
            continue;
        };
        if library
            .get_job(job_id)
            .await?
            .is_none_or(|job| job.state.is_active())
        {
            continue;
        }
        let path = entry.path();
        ended.push(EndedResumeDir {
            touched: resume_dir_touched(&path).await,
            title: title.to_owned(),
            job_id: job_id.to_owned(),
            path,
        });
    }
    ended.sort_by_key(|dir| std::cmp::Reverse(dir.touched));
    Ok(ended)
}

/// Gives an acquire of the title's audio the files an ended job downloaded
/// of it, so its fetch resumes them.
///
/// The folder changed last is taken over when the acquire's own job has
/// none yet; the title's others go. Taking one over renames it, so of two
/// jobs that try only one gets it, and the other starts over. What the
/// files are was recorded with them, so the store's plugin resumes only
/// what it would download again. A folder past [`RESUME_MAX_AGE`] is left
/// for [`super::prepare_work_dir`] to remove.
///
/// Only for a job that fetches the audio: one that wants the companion PDF
/// alone, or converts a stored copy, removes or abandons its own resume
/// folder at the end, and the download with it.
///
/// # Errors
///
/// Returns the library error when jobs or reservations cannot be read.
pub(super) async fn take_over_ended_downloads(
    library: &LibraryStore,
    req: &AcquireRequest,
) -> Result<()> {
    if req.job_id.as_deref().is_none_or(str::is_empty) {
        return Ok(());
    }
    let own = resume_dir_for(req);
    let now = std::time::SystemTime::now();
    for dir in ended_resume_dirs(library, &req.cache_dir).await? {
        let stale = dir
            .touched
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > RESUME_MAX_AGE);
        if dir.path == own || dir.title != status_key(req) || stale {
            continue;
        }
        let taken = !tokio::fs::try_exists(&own).await.unwrap_or(true)
            && tokio::fs::rename(&dir.path, &own).await.is_ok();
        if taken {
            tracing::info!(
                title = %dir.title,
                from = %dir.job_id,
                "resuming what an earlier job downloaded of the title"
            );
        } else {
            remove_resume_dir(&dir.path).await;
        }
        release_scratch(library, &dir.job_id, &dir.path).await;
    }
    Ok(())
}

/// Frees scratch that ended jobs hold when the acquire is short of it.
///
/// Ended jobs' resume folders count against the scratch quota like any
/// other. When less than half of it is left for this acquire they are
/// removed, the oldest first, until half is free: a download nobody may
/// ask for again does not refuse one that was asked for.
///
/// # Errors
///
/// Returns the library error when jobs or reservations cannot be read.
pub(super) async fn free_ended_downloads(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
) -> Result<()> {
    let Some(quota) = req.temp_quota_bytes else {
        return Ok(());
    };
    if req.job_id.as_deref().is_none_or(str::is_empty) {
        return Ok(());
    }
    let own = resume_dir_for(req);
    let mut ended = ended_resume_dirs(library, &req.cache_dir).await?;
    ended.retain(|dir| dir.path != own);
    let held = dir_size(&own).await;
    while let Some(oldest) = ended.pop() {
        if remaining_temp_budget_beside(library, req, work_dir, held).await? >= quota / 2 {
            break;
        }
        tracing::info!(
            title = %oldest.title,
            job = %oldest.job_id,
            "removing an ended job's partial download to free scratch"
        );
        remove_resume_dir(&oldest.path).await;
        release_scratch(library, &oldest.job_id, &oldest.path).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder names its job only when an acquire job's id ends it.
    #[test]
    fn a_resume_folder_names_its_title_and_job() {
        let job = "acquire-0f8fad5b-d9cb-469f-a165-70867728950e";
        assert_eq!(
            owner_of(&format!("7c9e6679-7425-40de-944b-e07fc1f90ae7-{job}")),
            Some(("7c9e6679-7425-40de-944b-e07fc1f90ae7", job))
        );
        assert_eq!(
            owner_of(&format!("odd-acquire-id-{job}")),
            Some(("odd-acquire-id", job))
        );
        for name in [
            "B00TEST",
            "B00TEST-acquire-1",
            "B00TEST-0f8fad5b-d9cb-469f-a165-70867728950e",
            job,
        ] {
            assert_eq!(owner_of(name), None, "{name}");
        }
    }
}
