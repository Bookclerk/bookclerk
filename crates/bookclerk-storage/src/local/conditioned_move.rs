//! Local moves of an object selected by its listing signature.
//!
//! All entry points run on a blocking worker. An atomic same-device rename
//! publishes a privately claimed file. A copy always retains the source.

use std::fs::{self, File, Metadata};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use super::atomic_move::rename_noreplace;
use super::{file_signature, fs_kind, io_for, FsKind, LocalFsBackend};
use crate::error::{Result, StorageError};
use crate::{bookclerk_meta_sidecar_key, MoveResult, ObjectMeta};

/// Open file identity and the attributes observed when it was selected.
struct PinnedFile {
    /// Keeps the selected inode alive even if an external writer replaces its name.
    handle: same_file::Handle,
    /// Attributes at selection, before the move may change the file's ctime.
    metadata: Metadata,
}

impl PinnedFile {
    /// Opens the body or metadata without separating the open and its identity.
    fn open(path: &Path) -> io::Result<Self> {
        Self::from_file(File::open(path)?)
    }

    /// Pins a file already opened by the publisher.
    fn from_file(file: File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        Ok(Self {
            handle: same_file::Handle::from_file(file)?,
            metadata,
        })
    }

    /// Rewinds a descriptor for a bounded read from this file.
    fn reader(&self) -> io::Result<File> {
        let mut file = self.handle.as_file().try_clone()?;
        file.rewind()?;
        Ok(file)
    }

    /// Computes a listing signature using this handle, including the Windows file index.
    fn signature(&self, meta: &Metadata, kind: FsKind) -> Option<String> {
        let base = file_signature(meta, kind)?;
        #[cfg(windows)]
        if kind.is_local() {
            if let Some(index) = fs_kind::file_index_of(self.handle.as_file()) {
                return Some(format!("{index:x}-{base}"));
            }
        }
        Some(base)
    }

    /// Checks the exact handle, size and write time of a published or claimed file.
    /// Renaming changes ctime, so it can only be used before the claim.
    fn verify_name(&self, path: &Path) -> Result<()> {
        let named = fs::symlink_metadata(path)?;
        let current = Self::open(path)?;
        if !named.is_file()
            || self.handle != current.handle
            || self.metadata.len() != current.metadata.len()
            || self.metadata.modified()? != current.metadata.modified()?
        {
            return Err(StorageError::Conflict(format!(
                "{} was replaced or edited",
                path.display()
            )));
        }
        Ok(())
    }

    /// Checks the bytes' attributes without relying on an unchanged link count.
    fn verify_content(&self) -> Result<()> {
        let now = self.handle.as_file().metadata()?;
        if now.len() != self.metadata.len() || now.modified()? != self.metadata.modified()? {
            return Err(StorageError::Conflict(
                "selected local file was edited".into(),
            ));
        }
        Ok(())
    }

    /// Checks for changes to the original open file, including changes during a copy.
    fn verify_unchanged(&self, kind: FsKind) -> Result<()> {
        let before = self.signature(&self.metadata, kind);
        if before.is_none() || self.signature(&self.handle.as_file().metadata()?, kind) != before {
            return Err(StorageError::Conflict("selected local file changed".into()));
        }
        Ok(())
    }
}

/// The selected body and its companion, opened before any archival work.
struct Selection {
    /// The listed object.
    body: PinnedFile,
    /// Companion opened alongside the body. An absent companion contributes default metadata.
    sidecar: Option<PinnedFile>,
}

impl Selection {
    /// Refreshes rename-induced ctime changes only for the restored, selected files.
    fn refresh_after_restore(&mut self, src: &Path, meta: &Path) -> Result<()> {
        self.body.verify_name(src)?;
        self.body.metadata = self.body.handle.as_file().metadata()?;
        if let Some(file) = &mut self.sidecar {
            file.verify_name(meta)?;
            file.metadata = file.handle.as_file().metadata()?;
        }
        Ok(())
    }

    /// Reads bounded metadata from the selected descriptor rather than from a mutable name.
    fn metadata(&self) -> Result<ObjectMeta> {
        let Some(file) = &self.sidecar else {
            return Ok(ObjectMeta::default());
        };
        let limit = super::MAX_SCALAR_OBJECT_BYTES;
        let mut data = Vec::new();
        file.verify_content()?;
        file.reader()?.take(limit + 1).read_to_end(&mut data)?;
        file.verify_content()?;
        if u64::try_from(data.len()).unwrap_or(u64::MAX) > limit {
            return Err(StorageError::PayloadTooLarge(
                "local move sidecar exceeds the scalar limit".into(),
            ));
        }
        serde_json::from_slice(&data)
            .map_err(|err| StorageError::Integrity(format!("invalid local move metadata: {err}")))
    }
}

/// Runs a conditioned move on the blocking pool.
///
/// # Errors
///
/// Returns a conflict on a changed identity, a collision, or a copy that
/// retained its source. Filesystem errors identify any required recovery.
pub(super) fn run(
    backend: &LocalFsBackend,
    from: &str,
    to: &str,
    expected: &str,
    no_overwrite: bool,
) -> Result<MoveResult> {
    let src = backend.resolve(from)?;
    let dest = backend.resolve(to)?;
    let source = match PinnedFile::open(&src) {
        Err(err) if err.kind() == io::ErrorKind::NotFound && dest.try_exists()? => {
            return Err(StorageError::Conflict(format!(
                "{from} is missing. The object at {to} cannot prove this move completed"
            )));
        }
        result => result.map_err(io_for(from))?,
    };
    let kind = backend
        .fs_kind_override
        .unwrap_or_else(|| fs_kind::classify(&src));
    if !source.metadata.is_file()
        || source.signature(&source.metadata, kind).as_deref() != Some(expected)
    {
        return Err(StorageError::Conflict(format!(
            "{from} changed since it was read"
        )));
    }
    if src == dest {
        return Ok(MoveResult {
            atomic: true,
            already_moved: false,
        });
    }
    let src_meta = backend.resolve(&bookclerk_meta_sidecar_key(from))?;
    let dst_meta = backend.resolve(&bookclerk_meta_sidecar_key(to))?;
    let sidecar = match PinnedFile::open(&src_meta) {
        Ok(file) => Some(file),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err.into()),
    };
    let mut selection = Selection {
        body: source,
        sidecar,
    };
    selection.body.verify_name(&src)?;
    selection.body.verify_unchanged(kind)?;
    let dest_dir = dest.parent().unwrap_or(&dest);
    fs::create_dir_all(dest_dir)?;
    let dest_kind = backend
        .fs_kind_override
        .unwrap_or_else(|| fs_kind::classify(dest_dir));
    let distinct = matches!((fs_kind::device_of(&src), fs_kind::device_of(dest_dir)), (Some(a), Some(b)) if a != b);
    if kind.is_local() && dest_kind.is_local() && !distinct {
        match move_on_device(
            &selection,
            &src,
            &dest,
            &src_meta,
            &dst_meta,
            no_overwrite,
            kind,
        ) {
            Err(StorageError::Io(err)) if rename_unavailable(&err) => {
                // Moving a name into and back out of recovery changes its ctime.
                // Verify the restored identity before adopting the new attributes.
                selection.refresh_after_restore(&src, &src_meta)?;
            }
            result => return result,
        }
    }
    archive_and_retain(&selection, &src, &dest, &dst_meta, kind)
}

/// Deletes `key` only while it is still the object listed as `expected`.
///
/// The body and its metadata sidecar are claimed under a private name in
/// one rename each, verified there, and only then unlinked, so a file that
/// replaced the listed one is never removed. A missing object is already
/// deleted. Runs on the blocking pool.
///
/// # Arguments
///
/// * `backend` - the local backend that owns `key`.
/// * `key` - the object to delete.
/// * `expected` - the listing signature of the object the caller selected.
///
/// # Errors
///
/// Returns a conflict when the object or its metadata changed since it
/// was listed, or when a claimed name could not be put back; filesystem
/// errors otherwise. Where a name cannot be claimed in one exclusive
/// rename (a network or userspace file system), the pinned file is checked
/// against its name right before the unlink instead (see
/// [`verified_unlink`]).
pub(super) fn delete(backend: &LocalFsBackend, key: &str, expected: &str) -> Result<()> {
    delete_racing(backend, key, expected, || {})
}

/// Runs [`delete`], calling `race` once the listed files are open and
/// before anything is checked against their names, so tests can stand in
/// for a writer that replaces a file mid-delete.
///
/// # Arguments
///
/// * `backend`, `key`, `expected` - as for [`delete`].
/// * `race` - runs after the body and sidecar are opened.
///
/// # Errors
///
/// As for [`delete`].
fn delete_racing(
    backend: &LocalFsBackend,
    key: &str,
    expected: &str,
    race: impl FnOnce(),
) -> Result<()> {
    if expected.is_empty() {
        return Err(StorageError::InvalidKey(format!(
            "{key}: a conditioned delete needs a listed identity"
        )));
    }
    let src = backend.resolve(key)?;
    let body = match PinnedFile::open(&src) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result.map_err(io_for(key))?,
    };
    let kind = backend
        .fs_kind_override
        .unwrap_or_else(|| fs_kind::classify(&src));
    if !body.metadata.is_file() || body.signature(&body.metadata, kind).as_deref() != Some(expected)
    {
        return Err(StorageError::Conflict(format!(
            "{key} changed since it was listed"
        )));
    }
    let src_meta = backend.resolve(&bookclerk_meta_sidecar_key(key))?;
    let sidecar = match PinnedFile::open(&src_meta) {
        Ok(file) => Some(file),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err.into()),
    };
    race();
    body.verify_name(&src)?;
    if !kind.is_local() {
        // A rename on a network share is not proven exclusive, so a claim
        // could not tell a replacement from the listed file there.
        return verified_unlink(body, sidecar, &src, &src_meta);
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(crate::list_index::MOVE_SCRATCH_PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let recovery = builder.tempdir_in(src.parent().unwrap_or(&src))?.keep();
    let mut body_claim = Claim::new(&src, &body, &recovery)?;
    let mut meta_claim = sidecar
        .as_ref()
        .map(|file| Claim::new(&src_meta, file, &recovery))
        .transpose()?;
    let claimed = (|| -> Result<()> {
        // Claim the sidecar first: when it fails, the body keeps its name
        // and its listed signature (a rename there and back changes ctime).
        if let Some(claim) = &mut meta_claim {
            claim.take(kind)?;
        }
        body_claim.take(kind)?;
        if meta_claim.is_none() && src_meta.try_exists()? {
            return Err(StorageError::Conflict(format!(
                "{key} gained metadata since it was listed"
            )));
        }
        Ok(())
    })();
    if let Err(cause) = claimed {
        let body_result = body_claim.restore();
        let meta_result = meta_claim.as_ref().map(Claim::restore).transpose();
        if body_result.is_err() || meta_result.is_err() {
            return Err(StorageError::Conflict(format!(
                "delete failed ({cause}). Inspect {} before retrying: body {body_result:?}, metadata {meta_result:?}",
                recovery.display()
            )));
        }
        let _ = fs::remove_dir(&recovery);
        return match cause {
            StorageError::Io(err) if rename_unavailable(&err) && !body_claim.claimed => {
                // No exclusive rename here, and nothing moved: fall back to
                // checking the pinned file against its name right before
                // the unlink.
                drop(body_claim);
                drop(meta_claim);
                verified_unlink(body, sidecar, &src, &src_meta)
            }
            cause => Err(cause),
        };
    }
    // Both names now hold exactly the selected files and nothing public
    // points at them, so unlinking them cannot remove anyone else's write.
    let body_saved = body_claim.saved.clone();
    let meta_saved = meta_claim.as_ref().map(|claim| claim.saved.clone());
    drop(body_claim);
    drop(meta_claim);
    // Close the pinned handles first: a file system without POSIX delete
    // semantics keeps an open file's directory entry until it is closed.
    drop(body);
    drop(sidecar);
    if let Err(err) = fs::remove_file(&body_saved) {
        // Nothing was removed: put both claimed names back.
        let body_result = rename_noreplace(&body_saved, &src);
        let meta_result = meta_saved
            .as_ref()
            .map(|saved| rename_noreplace(saved, &src_meta))
            .transpose();
        if body_result.is_err() || meta_result.is_err() {
            return Err(StorageError::Conflict(format!(
                "delete failed ({err}). Inspect {} before retrying: body {body_result:?}, metadata {meta_result:?}",
                recovery.display()
            )));
        }
        let _ = fs::remove_dir(&recovery);
        return Err(StorageError::Io(err));
    }
    // The body is gone, so the delete happened. A leftover sidecar sits in
    // the scratch folder, which listings skip.
    if let Some(saved) = meta_saved {
        if let Err(err) = fs::remove_file(&saved) {
            tracing::warn!(path = %saved.display(), error = %err, "could not remove a deleted object's metadata");
        }
    }
    let _ = fs::remove_dir(&recovery);
    sync_directory(src.parent());
    Ok(())
}

/// Deletes a pinned body and sidecar after checking each against its name.
///
/// Used where a name cannot be claimed in one exclusive rename (a network
/// or userspace file system, or a local one without `RENAME_NOREPLACE`).
/// A replacement that lands between the check and the unlink can still be
/// removed, so this narrows the race rather than closing it.
///
/// # Arguments
///
/// * `body` - the listed object, opened before the check.
/// * `sidecar` - its metadata companion, when one existed at open.
/// * `src` - the body's name.
/// * `src_meta` - the sidecar's name.
///
/// # Errors
///
/// Returns a conflict when either name no longer holds the pinned file;
/// filesystem errors otherwise.
fn verified_unlink(
    body: PinnedFile,
    sidecar: Option<PinnedFile>,
    src: &Path,
    src_meta: &Path,
) -> Result<()> {
    if let Some(file) = &sidecar {
        file.verify_name(src_meta)?;
    } else if src_meta.try_exists()? {
        return Err(StorageError::Conflict(format!(
            "{} gained metadata since it was listed",
            src.display()
        )));
    }
    body.verify_name(src)?;
    let has_sidecar = sidecar.is_some();
    drop(body);
    drop(sidecar);
    fs::remove_file(src)?;
    if has_sidecar {
        match fs::remove_file(src_meta) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => {
                tracing::warn!(path = %src_meta.display(), error = %err, "could not remove a deleted object's metadata");
            }
            _ => {}
        }
    }
    sync_directory(src.parent());
    Ok(())
}

/// A private name holds exactly what the filesystem moved out of a public name.
struct Claim<'a> {
    /// Original source name. Recovery never overwrites it.
    original: &'a Path,
    /// Private name under the source directory, with the original basename.
    saved: PathBuf,
    /// The object that the caller selected.
    selected: &'a PinnedFile,
    /// True only after this operation has successfully claimed the name.
    claimed: bool,
    /// True once the kernel has transferred the private name to its destination.
    published: bool,
}

impl<'a> Claim<'a> {
    /// Computes the recovery name without touching the filesystem.
    fn new(original: &'a Path, selected: &'a PinnedFile, recovery: &Path) -> Result<Self> {
        let name = original
            .file_name()
            .ok_or_else(|| StorageError::InvalidKey(original.display().to_string()))?;
        Ok(Self {
            original,
            saved: recovery.join(name),
            selected,
            claimed: false,
            published: false,
        })
    }

    /// Claims the name and then verifies what actually moved.
    fn take(&mut self, kind: FsKind) -> Result<()> {
        self.selected.verify_unchanged(kind)?;
        self.claim_and_verify()
    }

    /// Verifies the name actually removed by the kernel, including a racing replacement.
    fn claim_and_verify(&mut self) -> Result<()> {
        // Verify that exclusive rename works before moving a public name.
        // Recovery needs the same primitive if another upload arrives.
        rename_noreplace(self.original, &self.saved)?;
        self.claimed = true;
        self.selected.verify_name(&self.saved)
    }

    /// Transfers the private name in one kernel operation.
    fn publish(&mut self, dest: &Path, no_overwrite: bool) -> Result<()> {
        let result = if no_overwrite {
            rename_noreplace(&self.saved, dest)
        } else {
            fs::rename(&self.saved, dest)
        };
        result.map_err(|err| map_publish_error(err, dest))?;
        self.published = true;
        self.selected.verify_name(dest)
    }

    /// Restores a claimed file without replacing a later upload. If publication
    /// already removed its private name, recover from the open file descriptor.
    fn restore(&self) -> Result<()> {
        if !self.claimed {
            return Ok(());
        }
        if self.published {
            let mut copy = File::create_new(&self.saved)?;
            io::copy(&mut self.selected.reader()?, &mut copy)?;
            copy.sync_all()?;
        }
        rename_noreplace(&self.saved, self.original).map_err(|err| {
            StorageError::Conflict(format!(
                "Could not restore {}. File retained at {} ({err})",
                self.original.display(),
                self.saved.display(),
            ))
        })
    }
}

/// Distinguishes a filesystem without a usable single-rename publication.
fn rename_unavailable(error: &io::Error) -> bool {
    #[cfg(unix)]
    if matches!(error.raw_os_error(), Some(libc::ENOSYS | libc::EINVAL)) {
        return true;
    }
    matches!(
        error.kind(),
        io::ErrorKind::CrossesDevices | io::ErrorKind::Unsupported
    )
}

/// Reports target collisions as storage conflicts.
fn map_publish_error(err: io::Error, path: &Path) -> StorageError {
    if err.kind() == io::ErrorKind::AlreadyExists {
        StorageError::Conflict(format!("{} already exists", path.display()))
    } else {
        StorageError::Io(err)
    }
}

/// Claims both source names, verifies their identities, and publishes from the
/// private names. A failed restoration always leaves its private name intact.
fn move_on_device(
    selection: &Selection,
    src: &Path,
    dest: &Path,
    src_meta: &Path,
    dst_meta: &Path,
    no_overwrite: bool,
    kind: FsKind,
) -> Result<MoveResult> {
    if no_overwrite && (dest.try_exists()? || dst_meta.try_exists()?) {
        return Err(StorageError::Conflict(format!(
            "{} or its metadata already exists",
            dest.display()
        )));
    }
    // A caller permitting replacement expects old destination metadata to disappear.
    // Publish a fresh empty sidecar instead of unlinking a public name after the move.
    let empty_meta = if !no_overwrite && selection.sidecar.is_none() && dst_meta.try_exists()? {
        let mut stage = archive_temp(dest.parent().unwrap_or(dest))?;
        serde_json::to_writer(stage.as_file_mut(), &ObjectMeta::default())
            .map_err(io::Error::other)?;
        stage.as_file().sync_all()?;
        Some(stage)
    } else {
        None
    };
    let mut builder = tempfile::Builder::new();
    builder.prefix(crate::list_index::MOVE_SCRATCH_PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let recovery = builder.tempdir_in(src.parent().unwrap_or(src))?.keep();
    let mut body = Claim::new(src, &selection.body, &recovery)?;
    let mut meta = selection
        .sidecar
        .as_ref()
        .map(|file| Claim::new(src_meta, file, &recovery))
        .transpose()?;
    let publish = (|| -> Result<()> {
        body.take(kind)?;
        if let Some(claim) = &mut meta {
            claim.take(kind)?;
        }
        sync_directory(src.parent());
        sync_directory(Some(&recovery));
        body.publish(dest, no_overwrite)?;
        if let Some(claim) = &mut meta {
            claim.publish(dst_meta, no_overwrite)?;
            claim.selected.verify_name(dst_meta)?;
        } else if let Some(defaults) = empty_meta {
            let pinned = PinnedFile::from_file(defaults.as_file().try_clone()?)?;
            defaults.persist(dst_meta).map_err(|err| err.error)?;
            pinned.verify_name(dst_meta)?;
        } else if dst_meta.try_exists()? {
            return Err(StorageError::Conflict(format!(
                "{} has competing metadata",
                dest.display()
            )));
        }
        selection.body.verify_name(dest)?;
        Ok(())
    })();
    if let Err(cause) = publish {
        // Restoring one name must still be attempted if the other now has an occupant.
        let body_result = body.restore();
        let meta_result = meta.as_ref().map(Claim::restore).transpose();
        if body_result.is_err() || meta_result.is_err() {
            return Err(StorageError::Conflict(format!(
                "move failed ({cause}). Inspect {} before retrying: body {body_result:?}, metadata {meta_result:?}",
                recovery.display()
            )));
        }
        let _ = fs::remove_dir(&recovery);
        if body.published {
            return Err(StorageError::Conflict(format!(
                "Archive publication was interrupted ({cause}). Source restored at {}",
                src.display()
            )));
        }
        return Err(cause);
    }
    sync_directory(dest.parent());
    let _ = fs::remove_dir(recovery);
    sync_directory(src.parent());
    Ok(MoveResult {
        atomic: false,
        already_moved: false,
    })
}

/// Flushes directory entries on platforms that support directory fsync.
fn sync_directory(dir: Option<&Path>) {
    #[cfg(unix)]
    if let Some(handle) = dir.and_then(|path| File::open(path).ok()) {
        let _ = handle.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Copies verified bytes from the open file to a fresh staging file, with a
/// bounded working buffer. Returns the digest of the bytes actually copied.
fn stage_body(pinned: &PinnedFile, stage: &mut File, kind: FsKind) -> Result<String> {
    let length = pinned.metadata.len();
    if length > crate::bounded::MAX_SUPPORTED_OBJECT_BYTES {
        return Err(StorageError::PayloadTooLarge(
            "conditioned local archive exceeds the object limit".into(),
        ));
    }
    let mut reader = pinned.reader()?.take(length.saturating_add(1));
    let mut buffer = vec![0; 64 * 1024];
    let mut digest = Sha256::new();
    let mut bytes = 0;
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        bytes += u64::try_from(n).map_err(io::Error::other)?;
        digest.update(&buffer[..n]);
        stage.write_all(&buffer[..n])?;
    }
    if bytes != length {
        return Err(StorageError::Integrity(
            "selected local source changed length".into(),
        ));
    }
    pinned.verify_unchanged(kind)?;
    stage.sync_all()?;
    Ok(hex::encode(digest.finalize()))
}

/// Publishes a temporary file without overwriting another writer and checks the
/// archive name against its open file identity rather than looking up its size.
fn publish_copy(temp: NamedTempFile, dest: &Path) -> Result<PinnedFile> {
    let pinned = PinnedFile::from_file(temp.as_file().try_clone()?)?;
    match temp.persist_noclobber(dest) {
        Ok(_) => {
            pinned.verify_name(dest)?;
            Ok(pinned)
        }
        Err(err)
            if rename_unavailable(&err.error)
                || err.error.kind() == io::ErrorKind::PermissionDenied =>
        {
            copy_to_vacant_name(&pinned, dest)
        }
        Err(err) => Err(map_publish_error(err.error, dest)),
    }
}

/// Copies a staged file to an exclusively created public name on filesystems
/// without exclusive rename or hard links. The source stays in place even if an
/// interruption leaves a partial archive. Read back the published bytes before
/// accepting this non-atomic publication.
fn copy_to_vacant_name(staged: &PinnedFile, dest: &Path) -> Result<PinnedFile> {
    let mut file = File::create_new(dest).map_err(|err| map_publish_error(err, dest))?;
    io::copy(&mut staged.reader()?, &mut file)?;
    file.sync_all()?;
    let published = PinnedFile::from_file(file)?;
    let length = staged.metadata.len();
    if published.metadata.len() != length {
        return Err(StorageError::Integrity(format!(
            "{} changed length during publication",
            dest.display()
        )));
    }
    let mut expected = staged.reader()?.take(length);
    let mut actual = published.reader()?;
    let mut left = vec![0; 64 * 1024];
    let mut right = vec![0; left.len()];
    loop {
        let n = expected.read(&mut left)?;
        if n == 0 {
            break;
        }
        actual.read_exact(&mut right[..n])?;
        if left[..n] != right[..n] {
            return Err(StorageError::Integrity(format!(
                "{} differs from the staged file",
                dest.display()
            )));
        }
    }
    published.verify_name(dest)?;
    Ok(published)
}

/// Stages archive bytes in a filename excluded from listings and watcher events.
fn archive_temp(parent: &Path) -> io::Result<NamedTempFile> {
    tempfile::Builder::new()
        .prefix(".archive.bookclerk-tmp-")
        .tempfile_in(parent)
}

/// Archives the captured file and metadata, then returns a retention conflict.
/// No observation of a mutable archive name authorizes removing the source.
fn archive_and_retain(
    selection: &Selection,
    src: &Path,
    dest: &Path,
    dst_meta: &Path,
    kind: FsKind,
) -> Result<MoveResult> {
    if dest.try_exists()? || dst_meta.try_exists()? {
        return Err(StorageError::Conflict(format!(
            "{} or its metadata already exists. Source retained at {}",
            dest.display(),
            src.display()
        )));
    }
    let dir = dest.parent().unwrap_or(dest);
    let mut metadata = selection.metadata()?;
    let mut body = archive_temp(dir)?;
    let digest = stage_body(&selection.body, body.as_file_mut(), kind)?;
    if metadata
        .sha256_hex
        .as_deref()
        .is_some_and(|s| !digest.eq_ignore_ascii_case(s))
    {
        return Err(StorageError::Integrity(
            "captured metadata digest does not match captured body. Source retained".into(),
        ));
    }
    metadata.sha256_hex = Some(digest);
    metadata.content_length = Some(selection.body.metadata.len());
    let mut meta = archive_temp(dir)?;
    serde_json::to_writer(meta.as_file_mut(), &metadata).map_err(io::Error::other)?;
    meta.as_file().sync_all()?;
    let body = publish_copy(body, dest)?;
    let meta = publish_copy(meta, dst_meta).map_err(|cause| {
        StorageError::Conflict(format!(
            "Archive metadata publication failed ({cause}). Source retained at {}",
            src.display()
        ))
    })?;
    sync_directory(Some(dir));
    report_archive(&body, dest, &meta, dst_meta, src)
}

/// Confirms both published names still refer to the captured files before reporting the copy.
fn report_archive(
    body: &PinnedFile,
    dest: &Path,
    meta: &PinnedFile,
    dst_meta: &Path,
    src: &Path,
) -> Result<MoveResult> {
    body.verify_name(dest)
        .and_then(|()| meta.verify_name(dst_meta))
        .map_err(|cause| {
            StorageError::Conflict(format!(
                "Archive changed ({cause}). Source retained at {}",
                src.display()
            ))
        })?;
    Err(StorageError::Conflict(format!(
        "Archived at {}. Source retained at {} because a copy cannot safely remove it",
        dest.display(),
        src.display()
    )))
}

#[cfg(test)]
mod races;
#[cfg(test)]
mod tests;
