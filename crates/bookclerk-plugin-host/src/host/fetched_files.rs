//! Takes the files a `fetchTitle` reply names out of the guest's reach
//! before the host reads them.
//!
//! The guest writes a title into its own scratch and answers with paths.
//! Checking those paths and later reading them by name leaves a window: a
//! guest still running in between can swap a checked file, or a folder
//! above it, for a link to a host file, which the host would then read with
//! its own privileges (issue 1419). So each file is reached from a handle on
//! the fetch's cache directory without following any link, and the file
//! itself is moved into a host folder the guest is never granted (the
//! acquire's work directory, under the download cache root). Every later
//! read goes to that host copy, whose name the guest cannot touch.
//!
//! - Unix: every folder is opened with `openat(O_NOFOLLOW | O_DIRECTORY)`
//!   from the pinned root, and the file is moved with `renameat` from the
//!   folder handle. The moved entry is then checked, without following it,
//!   to be a regular file. When the work directory is on another file
//!   system, the file is opened with `O_NOFOLLOW` instead, checked through
//!   that handle and copied from it.
//! - Windows: every folder and then the file is opened without following
//!   reparse points (`FILE_FLAG_OPEN_REPARSE_POINT`) and without
//!   `FILE_SHARE_DELETE`, so none of them can be renamed or replaced while
//!   the host holds them, then the file is copied from its handle.
//!
//! When every storefront answers with streams instead of paths, the host
//! drains the bodies into its own folder and this module goes away; the
//! spelling check (`bookclerk_plugin_abi::fetched_relative_name`) stays
//! for the names those streams carry.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Moves every file a validated `fetchTitle` reply names into a new folder
/// under `into` and rewrites each path to its host copy.
///
/// The spelling is checked first, against the directory as sent and as it
/// resolved before the guest ran
/// (`bookclerk_plugin_abi::validate_fetched_paths`); a reply naming a file
/// outside it is refused before the disk is touched. Two entries naming the
/// same file share one host copy.
///
/// # Arguments
///
/// * `plain` - The validated reply; its paths are replaced by the host
///   copies.
/// * `cache_dir` - The `cacheDir` the host sent with the fetch.
/// * `root` - Where `cache_dir` resolved before the guest was asked
///   ([`super::source::prepare_fetch_dir`]).
/// * `into` - A host folder no guest is granted; created when missing.
///
/// # Errors
///
/// Returns a message naming the first file that is outside the cache
/// directory, is reached through a link, is not a regular file, or cannot be
/// moved.
pub(crate) async fn take_fetched_files(
    plain: &mut bookclerk_plugin_abi::PlainFetch,
    cache_dir: &Path,
    root: &Path,
    into: &Path,
) -> Result<(), String> {
    bookclerk_plugin_abi::validate_fetched_paths(plain, &[cache_dir, root])
        .map_err(|e| e.to_string())?;
    // Each distinct name once, in first-seen order, keyed to its index.
    let mut names: BTreeMap<PathBuf, usize> = BTreeMap::new();
    let mut order: Vec<PathBuf> = Vec::new();
    let mut per_file: Vec<PathBuf> = Vec::with_capacity(plain.files.len());
    for (index, file) in plain.files.iter().enumerate() {
        let path = Path::new(&file.path);
        let name = bookclerk_plugin_abi::fetched_relative_name(path, cache_dir)
            .or_else(|| bookclerk_plugin_abi::fetched_relative_name(path, root))
            .ok_or_else(|| {
                format!("fetched file {index} is outside the fetch's cache directory")
            })?;
        if !names.contains_key(&name) {
            names.insert(name.clone(), index);
            order.push(name.clone());
        }
        per_file.push(name);
    }
    tokio::fs::create_dir_all(into)
        .await
        .map_err(|e| format!("the acquire's work directory cannot be created: {e}"))?;
    let dest = into.join(format!("fetched-{}", uuid::Uuid::new_v4().simple()));
    tokio::fs::create_dir(&dest)
        .await
        .map_err(|e| format!("the fetched files' folder cannot be created: {e}"))?;
    let root = root.to_path_buf();
    let taken = tokio::task::spawn_blocking(move || {
        let mut taken = BTreeMap::new();
        for (slot, name) in order.iter().enumerate() {
            let index = names.get(name).copied().unwrap_or(slot);
            let copy = take_one(&root, name, &dest, slot)
                .map_err(|e| format!("fetched file {index} {e}"))?;
            taken.insert(name.clone(), copy);
        }
        Ok::<_, String>(taken)
    })
    .await
    .map_err(|e| format!("moving the fetched files stopped: {e}"))??;
    for (file, name) in plain.files.iter_mut().zip(&per_file) {
        if let Some(copy) = taken.get(name) {
            file.path = copy.display().to_string();
        }
    }
    Ok(())
}

/// Moves one file, reached from `root` by `name`, into `dest/<slot>/`.
///
/// # Arguments
///
/// * `root` - The pinned cache directory.
/// * `name` - The file's plain relative name below it.
/// * `dest` - The host folder for this fetch's files.
/// * `slot` - A number unique within this fetch, naming the file's own
///   subfolder so two files with the same base name never collide.
///
/// # Returns
///
/// The host copy's path, which keeps the file's base name.
///
/// # Errors
///
/// Returns a message (to follow "fetched file N") when a folder or the file
/// is a link, the file is not a regular file, or it cannot be moved.
fn take_one(root: &Path, name: &Path, dest: &Path, slot: usize) -> Result<PathBuf, String> {
    let mut parts: Vec<&std::ffi::OsStr> = name.iter().collect();
    let Some(base) = parts.pop() else {
        return Err("has no name".into());
    };
    let folder = dest.join(slot.to_string());
    std::fs::create_dir(&folder).map_err(|e| format!("cannot be given a folder: {e}"))?;
    platform::take(root, &parts, base, &folder)?;
    Ok(folder.join(base))
}

#[cfg(unix)]
mod platform {
    //! `openat` / `renameat` from folder handles, never following a link.

    use rustix::fs::{AtFlags, FileType, Mode, OFlags, CWD};
    use std::ffi::OsStr;
    use std::os::fd::OwnedFd;
    use std::path::Path;

    /// Opens the folder `name` under `base` without following a link.
    ///
    /// # Errors
    ///
    /// Returns the OS error; `ELOOP` or `ENOTDIR` when `name` is a link or
    /// not a folder.
    fn open_folder<Fd: std::os::fd::AsFd>(base: Fd, name: &OsStr) -> rustix::io::Result<OwnedFd> {
        rustix::fs::openat(
            base,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
    }

    /// Moves `root/parts.../base` into `folder/base`.
    ///
    /// # Arguments
    ///
    /// * `root` - The pinned cache directory; its last component may be the
    ///   guest's, so it is opened without following a link too.
    /// * `parts` - The folders between `root` and the file.
    /// * `base` - The file's name.
    /// * `folder` - The host folder to move it into.
    ///
    /// # Errors
    ///
    /// Returns a message when any step meets a link, the file is not a
    /// regular file, or the move fails.
    pub(super) fn take(
        root: &Path,
        parts: &[&OsStr],
        base: &OsStr,
        folder: &Path,
    ) -> Result<(), String> {
        let mut parent =
            open_folder(CWD, root.as_os_str()).map_err(|e| format!("cannot be reached: {e}"))?;
        for part in parts {
            parent = open_folder(&parent, part)
                .map_err(|e| format!("is under a folder that is a link or missing: {e}"))?;
        }
        let into = open_folder(CWD, folder.as_os_str())
            .map_err(|e| format!("cannot be given a folder: {e}"))?;
        // Checked before the move so an ordinary wrong answer (a folder, a
        // link) is refused in place, and again after it, since the guest
        // may swap the entry in between.
        let before = rustix::fs::statat(&parent, base, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|e| format!("cannot be read: {e}"))?;
        if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile {
            return Err("is not a regular file".into());
        }
        match rustix::fs::renameat(&parent, base, &into, base) {
            Ok(()) => {
                let moved = rustix::fs::statat(&into, base, AtFlags::SYMLINK_NOFOLLOW)
                    .map_err(|e| format!("cannot be read after the move: {e}"))?;
                if FileType::from_raw_mode(moved.st_mode) != FileType::RegularFile {
                    // Not read by anything: the work directory goes with the
                    // acquire. A link is removed now so nothing follows it.
                    let _ = rustix::fs::unlinkat(&into, base, AtFlags::empty());
                    return Err("is not a regular file".into());
                }
                Ok(())
            }
            Err(rustix::io::Errno::XDEV) => copy_across(&parent, base, &into),
            Err(err) => Err(format!("cannot be moved: {err}")),
        }
    }

    /// Copies the file from its own handle when the work directory is on
    /// another file system.
    ///
    /// # Errors
    ///
    /// Returns a message when the file is a link or not a regular file, or
    /// the copy fails.
    pub(super) fn copy_across(
        parent: &OwnedFd,
        base: &OsStr,
        into: &OwnedFd,
    ) -> Result<(), String> {
        // `NONBLOCK` so a FIFO the guest left there cannot stall the open.
        let source = rustix::fs::openat(
            parent,
            base,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| format!("is a link or cannot be opened: {e}"))?;
        let meta = rustix::fs::fstat(&source).map_err(|e| format!("cannot be read: {e}"))?;
        if FileType::from_raw_mode(meta.st_mode) != FileType::RegularFile {
            return Err("is not a regular file".into());
        }
        let target = rustix::fs::openat(
            into,
            base,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|e| format!("cannot be copied: {e}"))?;
        let mut source = std::fs::File::from(source);
        let mut target = std::fs::File::from(target);
        std::io::copy(&mut source, &mut target).map_err(|e| format!("cannot be copied: {e}"))?;
        target
            .sync_all()
            .map_err(|e| format!("cannot be copied: {e}"))
    }
}

#[cfg(windows)]
mod platform {
    //! Held handles that never follow a reparse point and cannot be renamed.

    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    /// Opens `path` without following a reparse point and without letting
    /// anyone rename or delete it while the handle is held.
    ///
    /// # Arguments
    ///
    /// * `path` - What to open.
    /// * `folder` - Whether it must be a folder (else a regular file).
    ///
    /// # Errors
    ///
    /// Returns a message when it cannot be opened, is a reparse point, or is
    /// not the kind asked for.
    fn hold(path: &Path, folder: bool) -> Result<File, String> {
        let mut flags = FILE_FLAG_OPEN_REPARSE_POINT;
        if folder {
            flags |= FILE_FLAG_BACKUP_SEMANTICS;
        }
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(flags)
            .open(path)
            .map_err(|e| format!("cannot be reached: {e}"))?;
        let attributes = file
            .metadata()
            .map_err(|e| format!("cannot be read: {e}"))?
            .file_attributes();
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err("is reached through a link".into());
        }
        match (attributes & FILE_ATTRIBUTE_DIRECTORY != 0, folder) {
            (true, false) => return Err("is not a regular file".into()),
            (false, true) => return Err("is under a name that is not a folder".into()),
            _ => {}
        }
        Ok(file)
    }

    /// Copies `root/parts.../base` into `folder/base` from a held handle.
    ///
    /// # Arguments
    ///
    /// * `root` - The pinned cache directory.
    /// * `parts` - The folders between `root` and the file.
    /// * `base` - The file's name.
    /// * `folder` - The host folder to copy it into.
    ///
    /// # Errors
    ///
    /// Returns a message when any step is a reparse point, the file is not
    /// a regular file, or the copy fails.
    pub(super) fn take(
        root: &Path,
        parts: &[&OsStr],
        base: &OsStr,
        folder: &Path,
    ) -> Result<(), String> {
        // Every folder stays held until the copy is done, so none of them
        // can be swapped for a junction in between.
        let mut held = Vec::with_capacity(parts.len() + 1);
        let mut path = PathBuf::from(root);
        held.push(hold(&path, true)?);
        for part in parts {
            path.push(part);
            held.push(hold(&path, true)?);
        }
        path.push(base);
        let mut source = hold(&path, false)?;
        let mut target = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(folder.join(base))
            .map_err(|e| format!("cannot be copied: {e}"))?;
        std::io::copy(&mut source, &mut target).map_err(|e| format!("cannot be copied: {e}"))?;
        target
            .sync_all()
            .map_err(|e| format!("cannot be copied: {e}"))?;
        drop(held);
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::platform::copy_across;
    use rustix::fs::{Mode, OFlags, CWD};
    use std::ffi::OsStr;

    /// Opens `path` as a folder handle for the copy.
    fn folder(path: &std::path::Path) -> std::os::fd::OwnedFd {
        rustix::fs::openat(
            CWD,
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap()
    }

    #[test]
    fn a_copy_across_file_systems_reads_only_a_regular_file_from_its_handle() {
        let from = tempfile::tempdir().unwrap();
        let into = tempfile::tempdir().unwrap();
        std::fs::write(from.path().join("book.m4b"), b"audio").unwrap();
        let (parent, target) = (folder(from.path()), folder(into.path()));

        copy_across(&parent, OsStr::new("book.m4b"), &target).unwrap();
        assert_eq!(
            std::fs::read(into.path().join("book.m4b")).unwrap(),
            b"audio"
        );
        // The host copy is never overwritten.
        let err = copy_across(&parent, OsStr::new("book.m4b"), &target).unwrap_err();
        assert!(err.contains("cannot be copied"), "{err}");

        let secret = into.path().join("secret");
        std::fs::write(&secret, b"host only").unwrap();
        std::os::unix::fs::symlink(&secret, from.path().join("link")).unwrap();
        let err = copy_across(&parent, OsStr::new("link"), &target).unwrap_err();
        assert!(err.contains("link"), "{err}");

        // A FIFO neither stalls the open nor passes as a file.
        #[cfg(target_os = "linux")]
        {
            rustix::fs::mknodat(
                &parent,
                "pipe",
                rustix::fs::FileType::Fifo,
                Mode::RUSR | Mode::WUSR,
                0,
            )
            .unwrap();
            let err = copy_across(&parent, OsStr::new("pipe"), &target).unwrap_err();
            assert!(err.contains("regular file"), "{err}");
        }

        std::fs::create_dir(from.path().join("dir")).unwrap();
        let err = copy_across(&parent, OsStr::new("dir"), &target).unwrap_err();
        assert!(err.contains("regular file"), "{err}");
    }
}
