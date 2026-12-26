//! The `chapter_align` job: align a metadata provider's chapter layout to
//! one edition's stored copy (`docs/adr/edition-chapters.md`, decision 3).
//!
//! An upload with an ASIN queues one once its files are stored, and an
//! Administrator queues one from the edition's chapters
//! (`POST /api/library/editions/{id}/chapters/realign`). The job asks the
//! providers for the edition's layout by its ASIN, reads the copy's audio
//! from the first of this node's destinations that holds every file with a
//! known running time, aligns the layout to it
//! ([`bookclerk_acquire::realign_copy`]) and records the provider and
//! processed claims; the resolver decides what the edition plays.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Context;
use bookclerk_acquire::{CopyAudio, PreparedAlignment, RealignOutcome, RealignTarget};
use bookclerk_config::OutputCopy;
use bookclerk_library::{
    sort_audio_files, EnqueueJobSpec, FileRole, JobKind, JobPayload, JobTrigger, ProbedAudioFile,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};
use crate::node_api::uploads::{owner_destinations, OwnerDestination};

/// Folder under the download cache that holds each alignment's copy while
/// it runs; the scratch sweep clears what a crash leaves.
#[doc(hidden)]
pub const SCRATCH_DIR: &str = "chapter-align";

/// Queues the alignment of `edition_id`'s chapters.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `edition_id` - The edition (`editions.id`).
/// * `trigger` - Who asked: an Administrator (`api`) or an upload
///   (`scheduler`).
///
/// # Returns
///
/// The admission outcome; an alignment of the edition already queued or
/// running is a [`AdmitJob::Duplicate`].
///
/// # Errors
///
/// Returns the admission error.
pub(crate) async fn enqueue_chapter_align(
    state: &AppState,
    edition_id: &str,
    trigger: JobTrigger,
) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::ChapterAlign,
            payload: JobPayload {
                title: Some(edition_id.to_string()),
                trigger,
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts,
            max_pending,
            run_after: None,
        },
    )
    .await
}

/// Runs a `chapter_align` job.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `payload` - The job's payload; [`JobPayload::title`] is the edition.
/// * `ctx` - The claim, for cancellation and the scratch registration.
///
/// # Returns
///
/// A one-line summary for the job row. An edition with no ASIN, no copy
/// on this node or no provider layout finishes with nothing recorded.
///
/// # Errors
///
/// Fails when the job is cancelled, the library cannot be read, or the
/// copy cannot be read from its destination.
#[doc(hidden)]
pub async fn run_chapter_align(
    state: &AppState,
    payload: &JobPayload,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let edition_id = payload
        .title
        .as_deref()
        .filter(|id| !id.is_empty())
        .context("chapter_align names no edition")?;
    let library = state.library_snapshot().await;
    let asins = library.edition_asins(edition_id).await?;
    let Some((asin, marketplace)) = asins.first() else {
        return Ok(format!(
            "edition {edition_id} has no ASIN to ask providers by"
        ));
    };
    let destinations = owner_destinations(state).await?;
    let files = library.edition_audio_files(edition_id).await?;
    let Some((destination, copy)) = copy_here(&destinations, &files) else {
        return Ok(format!(
            "edition {edition_id} has no copy with known running times on this node"
        ));
    };
    if job_cancelled(ctx, &library).await {
        anyhow::bail!("cancelled");
    }
    let target = RealignTarget {
        edition_id,
        asin,
        marketplace,
    };
    let copy_ms = copy.iter().fold(0u64, |sum, file| {
        sum.saturating_add(file.duration_ms().unwrap_or_default())
    });
    let providers = state.integrations.read().await.clone();
    let Some(plan) =
        PreparedAlignment::lookup(&providers, target, copy_ms, &destination.options).await
    else {
        return Ok(format!(
            "edition {edition_id}: no provider has a chapter layout"
        ));
    };
    let (scratch, quota) = {
        let cfg = state.config.read().await;
        (
            cfg.download_cache_dir()
                .join(SCRATCH_DIR)
                .join(uuid::Uuid::new_v4().simple().to_string()),
            cfg.jobs.temp_quota_bytes,
        )
    };
    let scratch_path = scratch.to_string_lossy().into_owned();
    let mut offset = 0u64;
    let mut required = 0u64;
    let mut transfers = Vec::new();
    let mut audio = Vec::with_capacity(copy.len());
    for (index, file) in copy.iter().enumerate() {
        if job_cancelled(ctx, &library).await {
            anyhow::bail!("cancelled");
        }
        let duration_ms = file.duration_ms().unwrap_or_default();
        let end = offset.saturating_add(duration_ms);
        let path = scratch.join(format!("{index:04}.{}", extension(&file.storage_key)));
        if plan.needs_audio(offset, end) {
            let size = destination.backend.probe(&file.storage_key).await?.size;
            required = required
                .checked_add(size)
                .context("chapter scratch size overflow")?;
            transfers.push((file.storage_key.as_str(), path.clone(), size));
        }
        audio.push(CopyAudio { path, duration_ms });
        offset = end;
    }
    anyhow::ensure!(
        required <= quota,
        "chapter alignment exceeds the scratch quota"
    );
    if let Some(ctx) = ctx {
        let cache_dir = state.config.read().await.download_cache_dir();
        bookclerk_acquire::reserve_scratch(
            &library,
            &cache_dir,
            &ctx.fence.job_id,
            &scratch,
            required,
            quota,
        )
        .await?;
    }
    let outcome: anyhow::Result<_> = async {
        tokio::fs::create_dir_all(&scratch).await?;
        for (key, path, size) in transfers {
            if job_cancelled(ctx, &library).await {
                anyhow::bail!("cancelled");
            }
            read_to(destination, key, &path, size).await?;
        }
        Ok(plan.record(&library, edition_id, &audio).await)
    }
    .await;
    match tokio::fs::remove_dir_all(&scratch).await {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(path = %scratch.display(), error = %err, "could not remove alignment scratch");
        }
        _ => {
            if let Some(ctx) = ctx {
                if let Err(err) = library
                    .unregister_job_temp_path(&ctx.fence.job_id, &scratch_path)
                    .await
                {
                    tracing::warn!(error = %err, "could not unregister alignment scratch");
                }
            }
        }
    }
    Ok(match outcome? {
        RealignOutcome::NoAudio => format!("edition {edition_id}: the copy has no running time"),
        RealignOutcome::NoLayout => {
            format!("edition {edition_id}: no provider has a chapter layout")
        }
        RealignOutcome::Recorded { provider, chapters } => format!(
            "edition {edition_id}: {chapters} chapters from {provider} aligned to the copy on {}",
            destination.id
        ),
    })
}

/// Streams `key` on `destination` into the file at `path`.
///
/// # Errors
///
/// Fails when the object cannot be read or the file written.
async fn read_to(
    destination: &OwnerDestination,
    key: &str,
    path: &Path,
    size: u64,
) -> anyhow::Result<()> {
    let (probe, mut body) = destination
        .backend
        .get_stream(key, None)
        .await
        .with_context(|| format!("read {key} from {}", destination.id))?;
    anyhow::ensure!(probe.size == size, "size of {key} changed before alignment");
    let mut out = tokio::fs::File::create(path).await?;
    let copied = tokio::io::copy(&mut (&mut body).take(size), &mut out).await?;
    let mut extra = [0];
    anyhow::ensure!(
        copied == size && body.read(&mut extra).await? == 0,
        "unexpected length of {key}"
    );
    out.flush().await?;
    Ok(())
}

/// The first whole copy of the edition on `destinations` whose files all
/// have a probed running time, and that copy's files in play order.
///
/// Destinations are tried in this node's order. On each, the files of one
/// library copy (`output.copies`) are taken together, never mixed with
/// another copy's: an upload or unnamed copy first, then the named copies
/// in format and quality order. A copy's files are its primary audio, then
/// its parts in playing order; its chapter files only when it has nothing
/// else, since they repeat the primary audio otherwise. A file that is
/// another language's recording of the copy is left out.
pub(crate) fn copy_here<'a>(
    destinations: &'a [OwnerDestination],
    files: &'a [ProbedAudioFile],
) -> Option<(&'a OwnerDestination, Vec<&'a ProbedAudioFile>)> {
    // Another language's recording of a copy is not one of its parts.
    let others = bookclerk_library::other_language_files(files);
    destinations.iter().find_map(|destination| {
        let here: Vec<&ProbedAudioFile> = files
            .iter()
            .filter(|file| file.destination == destination.id)
            .filter(|file| !others.contains(&(file.destination.clone(), file.storage_key.clone())))
            .collect();
        let copies: BTreeSet<&Option<OutputCopy>> = here.iter().map(|file| &file.copy).collect();
        copies.into_iter().find_map(|which| {
            let on = |roles: &[FileRole]| -> Vec<&ProbedAudioFile> {
                let mut picked: Vec<&ProbedAudioFile> = here
                    .iter()
                    .copied()
                    .filter(|file| &file.copy == which && roles.contains(&file.role))
                    .collect();
                sort_audio_files(&mut picked);
                picked.sort_by_key(|file| file.role != FileRole::Audio);
                picked
            };
            let mut copy = on(&[FileRole::Audio, FileRole::Part]);
            if copy.is_empty() {
                copy = on(&[FileRole::Chapter]);
            }
            let timed = !copy.is_empty()
                && copy
                    .iter()
                    .all(|file| file.duration_ms().is_some_and(|ms| ms > 0));
            timed.then_some((destination, copy))
        })
    })
}

/// The lower-case extension of `key`, which the decoder reads the format
/// hint from, or `bin` when it has none or an unusual one.
fn extension(key: &str) -> String {
    let name = key.rsplit('/').next().unwrap_or(key);
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .filter(|ext| {
            !ext.is_empty() && ext.len() <= 8 && ext.bytes().all(|b| b.is_ascii_alphanumeric())
        })
        .unwrap_or_else(|| "bin".to_string())
}

#[cfg(test)]
#[path = "chapter_align_tests.rs"]
mod tests;
