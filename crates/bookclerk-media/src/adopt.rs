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
    File(StagedFile),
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

/// The one file a job writes, while it is in the worker's folder.
///
/// Dropped before [`Self::take`] (the job failed, never started or was
/// cancelled), it removes the folder with what was written, except that a
/// file edited in place goes back where the caller had it. One that cannot
/// go back stays in the folder it is in, which the log names.
#[derive(Debug)]
pub(crate) struct StagedFile {
    /// The folder the worker writes in; removed when dropped.
    staging: TempDir,
    /// Where the caller wants the file.
    output: PathBuf,
    /// Whether the file is the caller's own, moved here to be edited, and
    /// still has to go back.
    owed: bool,
}

impl StagedFile {
    /// Moves the file to the output path, once it is known to be a regular
    /// file. A file already at that path stays unless it is replaced.
    ///
    /// # Errors
    ///
    /// Returns [`MediaError::OutputMissing`] when the folder holds no
    /// regular file of that name, and [`MediaError::Io`] when a move fails.
    fn take(&mut self) -> Result<()> {
        let missing = || MediaError::OutputMissing(self.output.clone());
        let (Some(parent), Some(name)) = (self.output.parent(), self.output.file_name()) else {
            return Err(missing());
        };
        // Looked at only in a folder the worker cannot reach, where it
        // cannot swap the file afterwards. What is refused goes with it.
        let mut taken = new_staging(parent)?;
        let candidate = taken.path().join(name);
        match std::fs::rename(self.staging.path().join(name), &candidate) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(missing()),
            Err(err) => return Err(err.into()),
        }
        // A file that could not be looked at may still be the caller's own,
        // so it is kept like one that could not move.
        let moved = match std::fs::symlink_metadata(&candidate) {
            Ok(found) if !found.is_file() => return Err(missing()),
            Ok(_) => std::fs::rename(&candidate, &self.output),
            Err(err) => Err(err),
        };
        if let (Err(err), true) = (&moved, self.owed) {
            taken.disable_cleanup(true);
            warn_kept(&self.output, &candidate, err);
        }
        self.owed = false;
        Ok(moved?)
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        if !self.owed {
            return;
        }
        match self.take() {
            Ok(()) => {}
            // Still owed: it never left the job's folder.
            Err(MediaError::Io(err)) if self.owed => {
                self.staging.disable_cleanup(true);
                let name = self.output.file_name().unwrap_or_default();
                warn_kept(&self.output, &self.staging.path().join(name), &err);
            }
            Err(err) => tracing::warn!(
                path = %self.output.display(),
                error = %err,
                "could not put back a file a media job was to edit"
            ),
        }
    }
}

/// Logs that the caller's file for `output` could not go back there and is
/// left at `kept`.
fn warn_kept(output: &Path, kept: &Path, err: &std::io::Error) {
    tracing::warn!(
        path = %output.display(),
        kept = %kept.display(),
        error = %err,
        "could not put back a file a media job was to edit; it is kept where it is"
    );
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
/// file itself moves into the new folder, and goes back when the job fails
/// or never starts. What a failed edit leaves is not known to be whole.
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
    let owed = job.edits_in_place();
    if owed {
        std::fs::rename(&output, &staged)?;
    }
    Ok((
        job.with_output(staged),
        Adoption::File(StagedFile {
            staging,
            output,
            owed,
        }),
    ))
}

impl Adoption {
    /// Moves what the worker wrote out of its reach, checks it there, puts it
    /// where the caller wants it, and removes the staging folder with
    /// anything left in it.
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
            Self::File(mut file) => file.take(),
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
                    if !moved.insert(top) {
                        continue;
                    }
                    match std::fs::rename(staging.path().join(top), taken.path().join(top)) {
                        Ok(()) => {}
                        // Where names ignore case, `Disc` and `disc` are one
                        // folder and it has moved already. The check below
                        // refuses a report whose files are not there.
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                        Err(err) => return Err(MediaError::Archive(format!("{top}: {err}"))),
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
