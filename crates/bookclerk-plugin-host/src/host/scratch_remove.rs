//! Removing paths under a guest's scratch folder without following links.
//!
//! A stopped `fetchTitle` leaves files in the guest's `TMPDIR`, and the host
//! removes them ([`super::source`]'s `FetchStop`). The guest process keeps
//! running while that happens and can still change its scratch, so a
//! removal that joined a relative path onto the scratch root would resolve
//! every parent component again, and a folder swapped for a link to a host
//! folder would point the removal outside the scratch.
//!
//! [`remove_under`] never resolves a component through a link or other
//! redirection: on Unix it walks the path from a handle opened on the root
//! (`openat` with `O_NOFOLLOW`, then `unlinkat` on the last component,
//! which is never followed); on Windows it opens every folder on the way
//! with `FILE_FLAG_OPEN_REPARSE_POINT`, refuses a reparse point, and holds
//! the folders open without `FILE_SHARE_DELETE` until the removal is done,
//! so none of them can be renamed or replaced in between.

use std::path::{Component, Path};

/// Removes `relative`, a file, link or empty folder under `root`, without
/// following a link or other redirection in any component.
///
/// The last component is removed itself (a link, not its target). A folder
/// on the way that is a link, a junction or not a folder at all stops the
/// removal with an error and nothing is removed.
///
/// # Arguments
///
/// * `root` - the scratch folder; opened as given, so it must be the host's
///   own path and not one the guest can redirect.
/// * `relative` - the path to remove, relative to `root`, made of normal
///   components only.
///
/// # Errors
///
/// [`std::io::ErrorKind::InvalidInput`] for an empty path or one with a
/// root, prefix, `.` or `..` component; otherwise the error of the open or
/// removal that failed, including a component that turned out to be a
/// link.
pub(super) fn remove_under(root: &Path, relative: &Path) -> std::io::Result<()> {
    let mut names = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) => names.push(name),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => {
                return Err(invalid(relative));
            }
        }
    }
    let Some((leaf, parents)) = names.split_last() else {
        return Err(invalid(relative));
    };
    imp::remove(root, parents, leaf)
}

/// The error for a path that is not a plain relative path.
fn invalid(relative: &Path) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        format!("not a plain relative path: {}", relative.display()),
    )
}

#[cfg(unix)]
#[allow(unsafe_code)] // openat / fstatat / unlinkat FFI on owned descriptors.
mod imp {
    //! Unix: walk from a descriptor on the root with `openat` and remove with
    //! `unlinkat`.

    use std::ffi::{CString, OsStr};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    /// Flags for opening a folder on the way: never through a link, never
    /// anything but a folder.
    const DIR_FLAGS: libc::c_int =
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

    /// See [`super::remove_under`].
    ///
    /// # Errors
    ///
    /// The error of the open, `fstatat` or `unlinkat` that failed.
    pub(super) fn remove(root: &Path, parents: &[&OsStr], leaf: &OsStr) -> std::io::Result<()> {
        let mut dir: OwnedFd = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(root)?
            .into();
        for name in parents {
            dir = open_dir_at(&dir, name)?;
        }
        let leaf = c_name(leaf)?;
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: `dir` is an open descriptor, `leaf` a NUL-terminated name
        // that outlives the call, and `stat` points to writable storage of
        // the right type.
        let rc = unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                leaf.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `fstatat` returned 0, so it filled `stat`.
        let mode = unsafe { stat.assume_init() }.st_mode;
        // A leaf swapped between the stat and the unlink only makes the
        // unlink fail: `unlinkat` never follows its last component.
        let flags = if mode & libc::S_IFMT == libc::S_IFDIR {
            libc::AT_REMOVEDIR
        } else {
            0
        };
        // SAFETY: `dir` is an open descriptor and `leaf` a NUL-terminated
        // name that outlives the call.
        let rc = unsafe { libc::unlinkat(dir.as_raw_fd(), leaf.as_ptr(), flags) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// Opens the folder `name` inside `parent`, refusing a link or anything
    /// but a folder.
    ///
    /// # Errors
    ///
    /// The `openat` error (`ELOOP` or `ENOTDIR` for a link, `ENOTDIR` for a
    /// file).
    fn open_dir_at(parent: &OwnedFd, name: &OsStr) -> std::io::Result<OwnedFd> {
        let name = c_name(name)?;
        // SAFETY: `parent` is an open descriptor and `name` a NUL-terminated
        // name that outlives the call.
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), DIR_FLAGS) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `openat` returned a new descriptor that nothing else owns.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// `name` as a C string.
    ///
    /// # Errors
    ///
    /// [`std::io::ErrorKind::InvalidInput`] when it holds a NUL byte.
    fn c_name(name: &OsStr) -> std::io::Result<CString> {
        CString::new(name.as_bytes())
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))
    }
}

#[cfg(windows)]
mod imp {
    //! Windows: pin every folder on the way, refusing reparse points, then
    //! remove the last component itself.

    use std::ffi::OsStr;
    use std::fs::File;
    use std::os::windows::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    /// See [`super::remove_under`].
    ///
    /// # Errors
    ///
    /// The error of the open or removal that failed, or
    /// [`std::io::ErrorKind::Other`] for a folder on the way that is a
    /// reparse point.
    pub(super) fn remove(root: &Path, parents: &[&OsStr], leaf: &OsStr) -> std::io::Result<()> {
        // Held until the removal is done: opened without FILE_SHARE_DELETE,
        // none of these folders can be renamed or replaced meanwhile.
        let mut pinned: Vec<File> = Vec::with_capacity(parents.len() + 1);
        let mut path = PathBuf::from(root);
        pinned.push(pin_dir(&path)?);
        for name in parents {
            path.push(name);
            pinned.push(pin_dir(&path)?);
        }
        path.push(leaf);
        let kind = std::fs::symlink_metadata(&path)?.file_type();
        // A link is removed as a link: a folder link or junction with
        // `remove_dir`, a file link with `remove_file`; neither follows it.
        let removed = if kind.is_dir() || kind.is_symlink_dir() {
            std::fs::remove_dir(&path)
        } else {
            std::fs::remove_file(&path)
        };
        drop(pinned);
        removed
    }

    /// Opens the folder at `path` itself (not what a reparse point names)
    /// and refuses it unless it is a plain folder.
    ///
    /// # Errors
    ///
    /// The open error, or [`std::io::ErrorKind::Other`] for a reparse
    /// point or a file.
    fn pin_dir(path: &Path) -> std::io::Result<File> {
        let dir = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let attributes = dir.metadata()?.file_attributes();
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || attributes & FILE_ATTRIBUTE_DIRECTORY == 0
        {
            return Err(std::io::Error::other(format!(
                "not a plain folder: {}",
                path.display()
            )));
        }
        Ok(dir)
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    //! Other platforms: no removal that is safe against redirection, so
    //! nothing is removed.

    use std::ffi::OsStr;
    use std::path::Path;

    /// Refuses every removal.
    ///
    /// # Errors
    ///
    /// Always [`std::io::ErrorKind::Unsupported`].
    pub(super) fn remove(_root: &Path, _parents: &[&OsStr], _leaf: &OsStr) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "no link-safe removal on this platform",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files, empty folders and links are removed; a link's target stays.
    #[test]
    fn removes_files_folders_and_links_themselves() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("a/b")).unwrap();
        std::fs::write(root.path().join("a/b/file.bin"), b"x").unwrap();
        std::fs::write(outside.path().join("target.bin"), b"keep").unwrap();

        remove_under(root.path(), Path::new("a/b/file.bin")).unwrap();
        remove_under(root.path(), Path::new("a/b")).unwrap();
        assert!(!root.path().join("a/b").exists());

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), root.path().join("a/link")).unwrap();
            remove_under(root.path(), Path::new("a/link")).unwrap();
            assert!(root.path().join("a").exists());
            assert!(std::fs::symlink_metadata(root.path().join("a/link")).is_err());
            assert!(
                outside.path().join("target.bin").exists(),
                "the link goes, not its target"
            );
        }
    }

    /// A folder on the way that was swapped for a link to a folder outside
    /// the scratch stops the removal: nothing outside is touched.
    #[cfg(unix)]
    #[test]
    fn a_linked_parent_stops_the_removal() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("sub")).unwrap();
        std::fs::write(outside.path().join("victim.bin"), b"keep").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("added")).unwrap();

        // `openat` with `O_NOFOLLOW | O_DIRECTORY` on a link answers
        // `ENOTDIR` on Linux and `ELOOP` elsewhere.
        let refused = [Some(libc::ELOOP), Some(libc::ENOTDIR)];
        let err = remove_under(root.path(), Path::new("added/victim.bin")).unwrap_err();
        assert!(refused.contains(&err.raw_os_error()), "{err}");
        let err = remove_under(root.path(), Path::new("added/sub")).unwrap_err();
        assert!(refused.contains(&err.raw_os_error()), "{err}");
        assert!(outside.path().join("victim.bin").exists());
        assert!(outside.path().join("sub").exists());
    }

    /// Only plain relative paths are accepted.
    #[test]
    fn refuses_paths_that_leave_the_root() {
        let root = tempfile::tempdir().unwrap();
        for path in ["", "../x", "a/../b", "./a"] {
            let err = remove_under(root.path(), Path::new(path)).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{path}");
        }
        let absolute = root.path().join("x");
        let err = remove_under(root.path(), &absolute).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    }
}
