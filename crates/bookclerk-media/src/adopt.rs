//! Taking a job's output out of the worker's reach before the host uses it.
//!
//! A worker that a crafted file took over may write anything in the folder
//! its jail grants: a symbolic link to the encryption key where the output
//! belongs, or a link among an archive's folders. So a job never writes to
//! its real output. [`stage`] gives it an empty folder of its own beside the
//! output and points the job there, which makes that folder the whole of the
//! worker's write grant. When the job is done, [`Adoption::adopt`] moves the
//! result out and only then looks at it: what it checks is no longer in a
//! folder the worker, or anything it left running, can change.

use std::path::{Path, PathBuf};

use bookclerk_archive::{EntryPath, Limits};
use tempfile::TempDir;

use crate::archive::check_report;
use crate::error::{MediaError, Result};
use crate::job::{MediaJob, MediaJobOutput};

/// Start of a staging folder's name; random characters follow.
const STAGING_PREFIX: &str = ".media-job-";

/// What the host takes over once a job is done.
#[derive(Debug)]
pub(crate) enum Adoption {
    /// The job writes nothing.
    Nothing,
    /// The job writes one file.
    File {
        /// The folder the worker writes in; removed when dropped.
        staging: TempDir,
        /// Where the caller wants the file.
        output: PathBuf,
    },
    /// The job expands an archive.
    Tree {
        /// The folder the worker expands into; removed when dropped.
        staging: TempDir,
        /// Where the caller wants the entries.
        output_dir: PathBuf,
        /// The caps the job runs under.
        limits: Limits,
    },
}

/// Creates an empty folder in `parent` (itself created when missing),
/// removed with everything in it when dropped.
///
/// # Errors
///
/// Returns an error when either folder cannot be created.
fn new_staging(parent: &Path) -> std::io::Result<TempDir> {
    std::fs::create_dir_all(parent)?;
    tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(parent)
}

/// Where the archive entry `path` sits under `root`.
fn entry_under(root: &Path, path: &EntryPath) -> PathBuf {
    path.components()
        .fold(root.to_path_buf(), |at, part| at.join(part))
}

/// Points `job` at a new empty folder inside the one it was to write in, so
/// what the host does with the result is on the same file system.
///
/// A job that edits its file in place has no room for a copy of it, so the
/// file itself moves into the new folder, and is gone with it when the job
/// fails: what a failed edit leaves is not known to be whole.
///
/// # Arguments
///
/// * `job` - The caller's job, naming its real output.
///
/// # Returns
///
/// The job for the worker, and what to adopt when it is done.
///
/// # Errors
///
/// Returns [`MediaError::Io`] when a folder cannot be created, the output
/// names no file, or a file to edit in place cannot be moved (it then stays
/// where it was).
pub(crate) fn stage(job: MediaJob) -> Result<(MediaJob, Adoption)> {
    if let MediaJob::ExtractArchive {
        input,
        output_dir,
        limits,
    } = job
    {
        let staging = new_staging(&output_dir)?;
        let job = MediaJob::ExtractArchive {
            input,
            output_dir: staging.path().to_path_buf(),
            limits,
        };
        return Ok((
            job,
            Adoption::Tree {
                staging,
                output_dir,
                limits,
            },
        ));
    }
    let Some(output) = job.output().map(Path::to_path_buf) else {
        return Ok((job, Adoption::Nothing));
    };
    let (Some(parent), Some(name)) = (output.parent(), output.file_name()) else {
        return Err(MediaError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "a media job's output names no file",
        )));
    };
    let staging = new_staging(parent)?;
    let staged = staging.path().join(name);
    if job.edits_in_place() {
        std::fs::rename(&output, &staged)?;
    }
    Ok((job.with_output(staged), Adoption::File { staging, output }))
}

impl Adoption {
    /// Moves what the worker wrote to where the caller wants it, checks it
    /// there, and removes the staging folder with anything left in it.
    ///
    /// # Arguments
    ///
    /// * `done` - The worker's checked reply.
    ///
    /// # Errors
    ///
    /// Returns [`MediaError::OutputMissing`] when the worker wrote no file,
    /// or left something that is not a regular file (a link, a folder);
    /// [`MediaError::Archive`] when an expansion is not what its report
    /// says ([`check_report`]), and [`MediaError::Io`] when a move fails.
    pub(crate) fn adopt(self, done: &MediaJobOutput) -> Result<()> {
        match self {
            Self::Nothing => Ok(()),
            Self::File { staging, output } => {
                let name = output.file_name().unwrap_or_default();
                match std::fs::rename(staging.path().join(name), &output) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        return Err(MediaError::OutputMissing(output));
                    }
                    Err(err) => return Err(err.into()),
                }
                // Looked at only now that the worker cannot swap it.
                let kind = std::fs::symlink_metadata(&output)?.file_type();
                if kind.is_file() {
                    return Ok(());
                }
                let removed = if kind.is_dir() {
                    std::fs::remove_dir_all(&output)
                } else {
                    std::fs::remove_file(&output)
                };
                if let Err(err) = removed {
                    tracing::warn!(
                        path = %output.display(),
                        error = %err,
                        "could not remove a media worker's refused output"
                    );
                }
                Err(MediaError::OutputMissing(output))
            }
            Self::Tree {
                staging,
                output_dir,
                limits,
            } => {
                let MediaJobOutput::Extracted { report } = done else {
                    return Err(MediaError::Archive(
                        "the worker answered with another job's result".into(),
                    ));
                };
                // The paths come from a report whose names were admitted
                // when it was read. Whole folders move out of the worker's
                // reach first, so what is checked is what is kept.
                let taken = new_staging(&output_dir)?;
                let mut moved = std::collections::BTreeSet::new();
                for entry in &report.written {
                    let Some(top) = entry.path.components().next() else {
                        continue;
                    };
                    if moved.insert(top) {
                        std::fs::rename(staging.path().join(top), taken.path().join(top))
                            .map_err(|err| MediaError::Archive(format!("{top}: {err}")))?;
                    }
                }
                check_report(report, taken.path(), &limits)?;
                // Only the reported files go on, into folders made here:
                // anything else the worker left beside them is counted by no
                // limit, and goes with `taken`.
                for entry in &report.written {
                    let path = entry_under(&output_dir, &entry.path);
                    if let Some(folder) = path.parent() {
                        std::fs::create_dir_all(folder)?;
                    }
                    std::fs::rename(entry_under(taken.path(), &entry.path), path)
                        .map_err(|err| MediaError::Archive(format!("{}: {err}", entry.path)))?;
                }
                Ok(())
            }
        }
    }
}
