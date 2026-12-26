//! Folders opened and walked without following a link.
//!
//! A guest can change the folders it may write while the host reads, measures
//! or empties them, so a path the host checked may lead somewhere else by the
//! time it is opened again. A [`Folder`] is held open instead, and everything
//! under it is reached by name from that handle:
//!
//! - on Unix with `openat` and `O_NOFOLLOW`, one name at a time;
//! - on Windows by path, while every folder on the way is held open without
//!   `FILE_SHARE_DELETE`, so none of them can be renamed or replaced, and a
//!   reparse point is refused.
//!
//! [`open_resolved`] opens a path whose links were already followed and
//! judged; [`walk`] visits a tree within [`WalkLimits`].

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};

pub(crate) use imp::Folder;

/// What a folder's entry is, never what a link points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryKind {
    /// A regular file.
    File,
    /// A folder.
    Folder,
    /// A link, junction, socket, device or FIFO.
    Other,
}

/// One entry's own facts, a link's rather than its target's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EntryStat {
    /// What the entry is.
    pub kind: EntryKind,
    /// Its size in bytes, as the file system states it.
    pub len: u64,
}

/// What [`open_resolved`] opened.
#[derive(Debug)]
pub(crate) enum Opened {
    /// A regular file, open for reading.
    File(File),
    /// A folder.
    Folder(Folder),
}

/// Opens `path` for reading, refusing a link in any component.
///
/// # Arguments
///
/// * `path` - an absolute path with its links already followed, as
///   [`crate::ProtectedPaths::check_host_file`] returns it. A component that
///   became a link since is what this refuses.
///
/// # Returns
///
/// The regular file or folder there.
///
/// # Errors
///
/// The error of the open that failed, including one on a link, and
/// [`io::ErrorKind::InvalidInput`] for a path that is relative or holds
/// `.` or `..`, or for anything but a regular file or folder.
pub(crate) fn open_resolved(path: &Path) -> io::Result<Opened> {
    let mut base = PathBuf::new();
    let mut names = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => base.push(component),
            Component::Normal(name) => names.push(name),
            Component::CurDir | Component::ParentDir => return Err(not_plain(path)),
        }
    }
    if !base.has_root() {
        return Err(not_plain(path));
    }
    let mut folder = Folder::open_root(&base)?;
    let Some((leaf, parents)) = names.split_last() else {
        return Ok(Opened::Folder(folder));
    };
    for name in parents {
        folder = folder.open_folder(name)?;
    }
    match folder.stat(leaf)?.kind {
        EntryKind::File => folder.open_file(leaf).map(Opened::File),
        EntryKind::Folder => folder.open_folder(leaf).map(Opened::Folder),
        EntryKind::Other => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "neither a regular file nor a folder",
        )),
    }
}

/// The error for a path that is not made of the components it must be.
pub(crate) fn not_plain(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("not a plain path: {}", path.display()),
    )
}

/// How much of a tree [`walk`] visits before it gives up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WalkLimits {
    /// Most entries visited, folders included.
    pub entries: usize,
    /// Most folders inside one another, which is also how many are held
    /// open at once.
    pub depth: usize,
}

/// What [`walk`] does with a folder or entry it cannot read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unreadable {
    /// The walk ends with the error.
    Fails,
    /// The walk goes on without an entry that went away meanwhile, and ends
    /// with any other error.
    FailsUnlessGone,
    /// The walk goes on without it.
    Skipped,
}

/// Why a [`walk`] did not visit the whole tree.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WalkError {
    /// The tree is past its [`WalkLimits`].
    #[error("the folder holds too many files or too deep a tree")]
    TooLarge,
    /// A folder or entry could not be read.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Visits every entry under `root`, following no link.
///
/// The folders it holds open keep nobody from renaming or removing them, so
/// a guest works on undisturbed while the host looks. On Windows, which
/// opens entries by path, a folder a guest swaps meanwhile can therefore
/// change what is listed or how much is counted, and nothing else: the walk
/// reads no file and removes nothing.
///
/// # Arguments
///
/// * `root` - the folder to walk; opened as given, so it must be the host's
///   own path and not one a guest can redirect.
/// * `limits` - where the walk gives up.
/// * `unreadable` - what happens to an entry that cannot be read, such as
///   one that went away meanwhile.
/// * `visit` - called with each entry's path relative to `root` and its own
///   facts, a folder before what it holds.
///
/// # Errors
///
/// [`WalkError::TooLarge`] past `limits`; [`WalkError::Io`] when `root`
/// cannot be read, or something in it that `unreadable` does not pass over.
pub(crate) fn walk(
    root: &Path,
    limits: WalkLimits,
    unreadable: Unreadable,
    mut visit: impl FnMut(&Path, EntryStat),
) -> Result<(), WalkError> {
    let mut left = limits.entries;
    let top = Folder::open_root_to_look(root)?;
    let names = list(&top, &mut left)?;
    // One frame for each folder on the way down: the folder, the names in
    // it still to visit, and its path from `root`.
    let mut stack = vec![(top, names, PathBuf::new())];
    while let Some((folder, names, relative)) = stack.last_mut() {
        let Some(name) = names.pop() else {
            stack.pop();
            continue;
        };
        let path = relative.join(&name);
        let inside = match folder.stat(&name) {
            Ok(stat) => {
                visit(&path, stat);
                match stat.kind {
                    EntryKind::Folder => Some(folder.open_folder(&name)),
                    EntryKind::File | EntryKind::Other => None,
                }
            }
            Err(err) => Some(Err(err)),
        };
        let listed = match inside {
            None => continue,
            Some(Ok(_)) if stack.len() >= limits.depth => return Err(WalkError::TooLarge),
            Some(Ok(child)) => list(&child, &mut left).map(|names| (child, names)),
            Some(Err(err)) => Err(WalkError::Io(err)),
        };
        let err = match listed {
            Ok((child, names)) => {
                stack.push((child, names, path));
                continue;
            }
            Err(WalkError::TooLarge) => return Err(WalkError::TooLarge),
            Err(WalkError::Io(err)) => err,
        };
        let passed_over = match unreadable {
            Unreadable::Fails => false,
            Unreadable::FailsUnlessGone => err.kind() == io::ErrorKind::NotFound,
            Unreadable::Skipped => true,
        };
        if !passed_over {
            return Err(err.into());
        }
    }
    Ok(())
}

/// The names in `folder`, taken off what is `left` of a walk's entries.
///
/// # Errors
///
/// [`WalkError::TooLarge`] when there are more names than are left, and
/// [`WalkError::Io`] when the folder cannot be listed.
fn list(folder: &Folder, left: &mut usize) -> Result<Vec<OsString>, WalkError> {
    let names = folder.names(*left)?.ok_or(WalkError::TooLarge)?;
    *left = left.saturating_sub(names.len());
    Ok(names)
}

#[cfg(unix)]
mod imp {
    //! Unix: names are resolved from a folder's descriptor.

    use std::ffi::{OsStr, OsString};
    use std::fs::File;
    use std::io;
    use std::os::fd::OwnedFd;
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::Path;

    use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags};

    use super::{EntryKind, EntryStat};

    /// Opening a folder only to reach what is in it, which needs search
    /// permission on it and no more.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const REACH: OFlags = OFlags::PATH;
    /// Opening a folder only to reach what is in it, which needs search
    /// permission on it and no more.
    #[cfg(target_vendor = "apple")]
    const REACH: OFlags = OFlags::from_bits_retain(libc::O_SEARCH.cast_unsigned());
    /// Opening a folder to reach what is in it.
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    const REACH: OFlags = OFlags::RDONLY;

    /// How a folder is opened: never through a link, never anything else.
    const FOLDER: OFlags = REACH
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    /// A folder held open, so what it holds is reached without resolving its
    /// path again.
    #[derive(Debug)]
    pub(crate) struct Folder(OwnedFd);

    impl Folder {
        /// Opens the folder at `path`; only its last component may not be a
        /// link.
        ///
        /// # Errors
        ///
        /// The open error (`ELOOP` or `ENOTDIR` for a link).
        pub(crate) fn open_root(path: &Path) -> io::Result<Self> {
            Ok(Self(rustix::fs::open(path, FOLDER, Mode::empty())?))
        }

        /// [`Self::open_root`] for a walk that only looks: here an open
        /// folder never keeps anyone from renaming or removing it.
        ///
        /// # Errors
        ///
        /// As [`Self::open_root`].
        pub(crate) fn open_root_to_look(path: &Path) -> io::Result<Self> {
            Self::open_root(path)
        }

        /// Opens the folder `name` inside this one.
        ///
        /// # Errors
        ///
        /// The open error (`ELOOP` or `ENOTDIR` for a link).
        pub(crate) fn open_folder(&self, name: &OsStr) -> io::Result<Self> {
            Ok(Self(rustix::fs::openat(
                &self.0,
                name,
                FOLDER,
                Mode::empty(),
            )?))
        }

        /// Opens the regular file `name` inside this folder for reading.
        ///
        /// # Errors
        ///
        /// The open error (`ELOOP` for a link), and
        /// [`io::ErrorKind::InvalidInput`] for anything but a regular file.
        pub(crate) fn open_file(&self, name: &OsStr) -> io::Result<File> {
            // Non-blocking, so a FIFO put there meanwhile cannot hang the
            // open; it changes nothing for a regular file.
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let file = File::from(rustix::fs::openat(&self.0, name, flags, Mode::empty())?);
            if file.metadata()?.is_file() {
                Ok(file)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "not a regular file",
                ))
            }
        }

        /// The facts of the entry `name` itself.
        ///
        /// # Errors
        ///
        /// The `fstatat` error.
        pub(crate) fn stat(&self, name: &OsStr) -> io::Result<EntryStat> {
            let stat = rustix::fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)?;
            Ok(EntryStat {
                kind: match FileType::from_raw_mode(stat.st_mode) {
                    FileType::RegularFile => EntryKind::File,
                    FileType::Directory => EntryKind::Folder,
                    FileType::Symlink
                    | FileType::Fifo
                    | FileType::Socket
                    | FileType::CharacterDevice
                    | FileType::BlockDevice
                    | FileType::Unknown => EntryKind::Other,
                },
                len: u64::try_from(stat.st_size).unwrap_or(0),
            })
        }

        /// The names in this folder, or `None` when there are more than
        /// `max`.
        ///
        /// # Errors
        ///
        /// The error of listing it, such as a folder that may not be read.
        pub(crate) fn names(&self, max: usize) -> io::Result<Option<Vec<OsString>>> {
            let mut names = Vec::new();
            // Reaching a folder is not reading it: list a readable handle on
            // the same folder.
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
            let readable = rustix::fs::openat(&self.0, ".", flags, Mode::empty())?;
            for entry in Dir::new(readable)? {
                let entry = entry?;
                let name = entry.file_name().to_bytes();
                if matches!(name, b"." | b"..") {
                    continue;
                }
                if names.len() == max {
                    return Ok(None);
                }
                names.push(OsStr::from_bytes(name).to_os_string());
            }
            Ok(Some(names))
        }

        /// Removes the file, link or empty folder `name` itself.
        ///
        /// # Errors
        ///
        /// The `fstatat` or `unlinkat` error.
        pub(crate) fn remove(&self, name: &OsStr) -> io::Result<()> {
            // An entry swapped between the stat and the unlink only makes
            // the unlink fail: `unlinkat` never follows its last component.
            let flags = match self.stat(name)?.kind {
                EntryKind::Folder => AtFlags::REMOVEDIR,
                EntryKind::File | EntryKind::Other => AtFlags::empty(),
            };
            Ok(rustix::fs::unlinkat(&self.0, name, flags)?)
        }
    }
}

#[cfg(windows)]
mod imp {
    //! Windows: paths, under folders pinned for as long as they are used.

    use std::ffi::{OsStr, OsString};
    use std::fs::{File, Metadata, OpenOptions};
    use std::io;
    use std::os::windows::fs::{FileTypeExt as _, MetadataExt as _, OpenOptionsExt as _};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    use super::{EntryKind, EntryStat};

    /// A folder held open together with those it was reached through.
    ///
    /// Unless opened only to look, they are opened without
    /// `FILE_SHARE_DELETE`, so none can be renamed or replaced while this
    /// value lives and its path keeps naming it.
    #[derive(Debug)]
    pub(crate) struct Folder {
        /// Where the folder is.
        path: PathBuf,
        /// The folder and those above it, back to the one opened as the
        /// root.
        pinned: Vec<Arc<File>>,
        /// What others may do to the folders while they are open, also for
        /// those opened through this one.
        share: u32,
    }

    impl Folder {
        /// Opens the folder at `path`; only its last component may not be a
        /// link.
        ///
        /// # Errors
        ///
        /// The open error, or [`io::ErrorKind::Other`] for a reparse point
        /// or a file.
        pub(crate) fn open_root(path: &Path) -> io::Result<Self> {
            Self::open_sharing(path, FILE_SHARE_READ | FILE_SHARE_WRITE)
        }

        /// [`Self::open_root`] for a walk that only looks: this folder and
        /// those opened through it can be renamed or removed meanwhile, so
        /// a guest's own work on them does not fail.
        ///
        /// # Errors
        ///
        /// As [`Self::open_root`].
        pub(crate) fn open_root_to_look(path: &Path) -> io::Result<Self> {
            Self::open_sharing(path, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        }

        /// Opens the folder at `path` as a root, with the given share mode.
        ///
        /// # Errors
        ///
        /// As [`Self::open_root`].
        fn open_sharing(path: &Path, share: u32) -> io::Result<Self> {
            Ok(Self {
                path: path.to_path_buf(),
                pinned: vec![Arc::new(pin(path, share)?)],
                share,
            })
        }

        /// Opens the folder `name` inside this one.
        ///
        /// # Errors
        ///
        /// The open error, or [`io::ErrorKind::Other`] for a reparse point
        /// or a file.
        pub(crate) fn open_folder(&self, name: &OsStr) -> io::Result<Self> {
            let path = self.path.join(name);
            let mut pinned = self.pinned.clone();
            pinned.push(Arc::new(pin(&path, self.share)?));
            Ok(Self {
                path,
                pinned,
                share: self.share,
            })
        }

        /// Opens the regular file `name` inside this folder for reading.
        ///
        /// # Errors
        ///
        /// The open error, and [`io::ErrorKind::InvalidInput`] for a link
        /// or anything but a regular file.
        pub(crate) fn open_file(&self, name: &OsStr) -> io::Result<File> {
            let file = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.path.join(name))?;
            match kind_of(&file.metadata()?) {
                EntryKind::File => Ok(file),
                EntryKind::Folder | EntryKind::Other => Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "not a regular file",
                )),
            }
        }

        /// The facts of the entry `name` itself.
        ///
        /// # Errors
        ///
        /// The error of reading them.
        pub(crate) fn stat(&self, name: &OsStr) -> io::Result<EntryStat> {
            let meta = std::fs::symlink_metadata(self.path.join(name))?;
            Ok(EntryStat {
                kind: kind_of(&meta),
                len: meta.len(),
            })
        }

        /// The names in this folder, or `None` when there are more than
        /// `max`.
        ///
        /// # Errors
        ///
        /// The error of listing it, such as a folder that may not be read.
        pub(crate) fn names(&self, max: usize) -> io::Result<Option<Vec<OsString>>> {
            let mut names = Vec::new();
            for entry in std::fs::read_dir(&self.path)? {
                let entry = entry?;
                if names.len() == max {
                    return Ok(None);
                }
                names.push(entry.file_name());
            }
            Ok(Some(names))
        }

        /// Removes the file, link or empty folder `name` itself.
        ///
        /// # Errors
        ///
        /// The error of reading its kind or of the removal.
        pub(crate) fn remove(&self, name: &OsStr) -> io::Result<()> {
            let path = self.path.join(name);
            let kind = std::fs::symlink_metadata(&path)?.file_type();
            // A link is removed as a link: a folder link or junction with
            // `remove_dir`, a file link with `remove_file`; neither follows.
            if kind.is_dir() || kind.is_symlink_dir() {
                std::fs::remove_dir(&path)
            } else {
                std::fs::remove_file(&path)
            }
        }
    }

    /// What `meta`, read without following a link, describes.
    fn kind_of(meta: &Metadata) -> EntryKind {
        let attributes = meta.file_attributes();
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            EntryKind::Other
        } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            EntryKind::Folder
        } else {
            EntryKind::File
        }
    }

    /// Opens the folder at `path` itself (not what a reparse point names)
    /// and refuses it unless it is a plain folder. `share` is what others
    /// may do to it meanwhile.
    ///
    /// # Errors
    ///
    /// The open error, or [`io::ErrorKind::Other`] for a reparse point or a
    /// file.
    fn pin(path: &Path, share: u32) -> io::Result<File> {
        let folder = OpenOptions::new()
            .read(true)
            .share_mode(share)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        match kind_of(&folder.metadata()?) {
            EntryKind::Folder => Ok(folder),
            EntryKind::File | EntryKind::Other => Err(io::Error::other(format!(
                "not a plain folder: {}",
                path.display()
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::ffi::OsStr;

    use super::*;

    /// Generous limits for trees a test builds.
    const LIMITS: WalkLimits = WalkLimits {
        entries: 100,
        depth: 8,
    };

    /// The relative paths a walk of `root` visits, sorted.
    fn visited(root: &Path, limits: WalkLimits) -> Result<Vec<PathBuf>, WalkError> {
        let mut paths = Vec::new();
        walk(root, limits, Unreadable::Fails, |path, _| {
            paths.push(path.to_path_buf());
        })?;
        paths.sort();
        Ok(paths)
    }

    #[test]
    fn a_walk_visits_every_entry_within_its_limits() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("a/b")).unwrap();
        std::fs::write(root.path().join("a/b/file"), b"1234").unwrap();
        let mut bytes = 0;
        walk(root.path(), LIMITS, Unreadable::Fails, |_, stat| {
            if stat.kind == EntryKind::File {
                bytes += stat.len;
            }
        })
        .unwrap();
        assert_eq!(bytes, 4);
        let all: Vec<PathBuf> = ["a", "a/b", "a/b/file"].map(PathBuf::from).into();
        assert_eq!(visited(root.path(), LIMITS).unwrap(), all);
        let exactly = WalkLimits {
            entries: 3,
            depth: 3,
        };
        assert_eq!(visited(root.path(), exactly).unwrap(), all);
        for limits in [
            WalkLimits {
                entries: 2,
                depth: 3,
            },
            WalkLimits {
                entries: 3,
                depth: 2,
            },
        ] {
            let err = visited(root.path(), limits).unwrap_err();
            assert!(matches!(err, WalkError::TooLarge), "{err}");
        }
    }

    /// A guest renames and removes its folders while the host looks at them.
    #[test]
    fn a_walk_keeps_nobody_from_moving_what_it_holds_open() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("a")).unwrap();
        std::fs::write(root.path().join("a/file"), b"x").unwrap();
        walk(root.path(), LIMITS, Unreadable::Skipped, |path, _| {
            if path.ends_with("file") {
                std::fs::remove_file(root.path().join("a/file")).unwrap();
                std::fs::rename(root.path().join("a"), root.path().join("b")).unwrap();
            }
        })
        .unwrap();
        assert!(root.path().join("b").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_walk_lists_a_link_and_stays_out_of_its_target() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), b"x").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();
        assert_eq!(
            visited(root.path(), LIMITS).unwrap(),
            [PathBuf::from("link")]
        );
        assert!(visited(&root.path().join("link"), LIMITS).is_err());
    }

    #[test]
    fn a_resolved_path_opens_a_file_or_a_folder() {
        let root = tempfile::tempdir().unwrap();
        let real = dunce::canonicalize(root.path()).unwrap();
        std::fs::create_dir(real.join("d")).unwrap();
        std::fs::write(real.join("d/f"), b"text").unwrap();
        assert!(matches!(
            open_resolved(&real.join("d/f")),
            Ok(Opened::File(_))
        ));
        assert!(matches!(
            open_resolved(&real.join("d")),
            Ok(Opened::Folder(_))
        ));
        assert!(open_resolved(&real.join("missing")).is_err());
        assert!(open_resolved(Path::new("d/f")).is_err());
        assert!(open_resolved(&real.join("d/../d/f")).is_err());
    }

    /// The race of a checked path: a folder or file on the way turns into a
    /// link after the check, and the open refuses it.
    #[cfg(unix)]
    #[test]
    fn a_component_that_became_a_link_is_not_followed() {
        let root = tempfile::tempdir().unwrap();
        let real = dunce::canonicalize(root.path()).unwrap();
        std::fs::create_dir(real.join("secret")).unwrap();
        std::fs::write(real.join("secret/key"), b"key").unwrap();
        std::os::unix::fs::symlink(real.join("secret"), real.join("folder")).unwrap();
        std::os::unix::fs::symlink(real.join("secret/key"), real.join("file")).unwrap();
        for path in ["folder/key", "folder", "file"] {
            assert!(open_resolved(&real.join(path)).is_err(), "{path}");
        }
        // The same race lost between the kind check and the open.
        let folder = Folder::open_root(&real).unwrap();
        assert!(folder.open_file(OsStr::new("file")).is_err());
        assert!(folder.open_folder(OsStr::new("folder")).is_err());
    }

    /// A FIFO neither hangs the open nor counts as a file.
    #[cfg(unix)]
    #[test]
    fn a_fifo_is_refused_without_waiting_for_a_writer() {
        let root = tempfile::tempdir().unwrap();
        let real = dunce::canonicalize(root.path()).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(real.join("pipe"))
            .status()
            .unwrap();
        assert!(made.success());
        assert!(open_resolved(&real.join("pipe")).is_err());
        let folder = Folder::open_root(&real).unwrap();
        assert!(folder.open_file(OsStr::new("pipe")).is_err());
    }
}
