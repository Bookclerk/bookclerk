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
//!   that handle and copied from it, and its entry is then unlinked.
//! - Windows: every folder and then the file is opened without following
//!   reparse points (`FILE_FLAG_OPEN_REPARSE_POINT`) and without
//!   `FILE_SHARE_DELETE` (folders also without `FILE_SHARE_WRITE`), so none
//!   of them can be renamed, replaced or turned into a junction while the
//!   host holds them. The folders are checked again once the file is held,
//!   then the file is copied from its handle and its entry removed while
//!   the folders are still held.
//!
//! A copy runs on a blocking thread that outlives a dropped fetch, so it
//! reads in chunks and stops as soon as the acquire is cancelled or the
//! copies outgrow the acquire's remaining scratch ([`CopyLimits`]).
//!
//! When every storefront answers with streams instead of paths, the host
//! drains the bodies into its own folder and this module goes away; the
//! spelling check (`bookclerk_plugin_abi::fetched_relative_name`) stays
//! for the names those streams carry.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Bytes read and written per step of a copy, between checks of the
/// cancel flag and the budget.
const COPY_CHUNK: usize = 1 << 20;

/// What stops a copy of fetched files early: the acquire's cancel flag and
/// the scratch it has left. A move within one file system costs no space
/// and is only stopped by the flag.
#[derive(Clone, Debug, Default)]
pub(crate) struct CopyLimits {
    /// Set by the acquire's watchdog when it is cancelled or over quota;
    /// `None` when nothing watches the fetch.
    pub(crate) cancel: Option<Arc<AtomicBool>>,
    /// Bytes the copies of one reply may write in total, the acquire's
    /// remaining scratch; `None` for no limit.
    pub(crate) max_bytes: Option<u64>,
}

impl CopyLimits {
    /// Fails when the acquire was cancelled.
    ///
    /// # Errors
    ///
    /// Returns a message (to follow "fetched file N") when the flag is set.
    fn check(&self) -> Result<(), String> {
        match &self.cancel {
            Some(flag) if flag.load(Ordering::SeqCst) => {
                Err("was not taken: the acquire was cancelled or ran out of scratch".into())
            }
            _ => Ok(()),
        }
    }
}

/// Copies `source` into `target` in chunks, checking `limits` before each
/// one and charging what it writes to `left`.
///
/// # Arguments
///
/// * `source` - The guest's file, read from its handle.
/// * `target` - The host copy.
/// * `limits` - The cancel flag to honour.
/// * `left` - Bytes the copies may still write; lowered by this copy.
///
/// # Errors
///
/// Returns a message (to follow "fetched file N") when the acquire is
/// cancelled, the file is larger than `left` allows, or a read or write
/// fails.
fn bounded_copy<R: Read, W: Write>(
    source: &mut R,
    target: &mut W,
    limits: &CopyLimits,
    left: &mut Option<u64>,
) -> Result<(), String> {
    let mut chunk = vec![0_u8; COPY_CHUNK];
    loop {
        limits.check()?;
        let read = source
            .read(&mut chunk)
            .map_err(|e| format!("cannot be copied: {e}"))?;
        if read == 0 {
            return Ok(());
        }
        if let Some(left) = left {
            let size = u64::try_from(read).unwrap_or(u64::MAX);
            *left = left
                .checked_sub(size)
                .ok_or("is larger than the acquire's remaining scratch")?;
        }
        target
            .write_all(chunk.get(..read).unwrap_or_default())
            .map_err(|e| format!("cannot be copied: {e}"))?;
    }
}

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
/// * `limits` - The acquire's cancel flag and remaining scratch, which stop
///   a copy that is still running after the fetch was dropped.
///
/// # Errors
///
/// Returns a message naming the first file that is outside the cache
/// directory, is reached through a link, is not a regular file, or cannot be
/// moved, or saying the acquire was cancelled or ran out of scratch.
pub(crate) async fn take_fetched_files(
    plain: &mut bookclerk_plugin_abi::PlainFetch,
    cache_dir: &Path,
    root: &Path,
    into: &Path,
    limits: CopyLimits,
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
        let mut left = limits.max_bytes;
        for (slot, name) in order.iter().enumerate() {
            let index = names.get(name).copied().unwrap_or(slot);
            let copy = take_one(&root, name, &dest, slot, &limits, &mut left)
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
/// * `limits` - The acquire's cancel flag.
/// * `left` - Bytes a copy may still write; lowered by this file's copy.
///
/// # Returns
///
/// The host copy's path, which keeps the file's base name.
///
/// # Errors
///
/// Returns a message (to follow "fetched file N") when a folder or the file
/// is a link, the file is not a regular file, it cannot be moved, or the
/// limits stop it.
fn take_one(
    root: &Path,
    name: &Path,
    dest: &Path,
    slot: usize,
    limits: &CopyLimits,
    left: &mut Option<u64>,
) -> Result<PathBuf, String> {
    limits.check()?;
    let mut parts: Vec<&std::ffi::OsStr> = name.iter().collect();
    let Some(base) = parts.pop() else {
        return Err("has no name".into());
    };
    let folder = dest.join(slot.to_string());
    std::fs::create_dir(&folder).map_err(|e| format!("cannot be given a folder: {e}"))?;
    platform::take(root, &parts, base, &folder, limits, left)?;
    Ok(folder.join(base))
}

#[cfg(unix)]
mod platform {
    //! `openat` / `renameat` from folder handles, never following a link.

    use super::{bounded_copy, CopyLimits};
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
    /// * `limits` - The acquire's cancel flag, for a copy.
    /// * `left` - Bytes a copy may still write.
    ///
    /// # Errors
    ///
    /// Returns a message when any step meets a link, the file is not a
    /// regular file, the move fails, or the limits stop a copy.
    pub(super) fn take(
        root: &Path,
        parts: &[&OsStr],
        base: &OsStr,
        folder: &Path,
        limits: &CopyLimits,
        left: &mut Option<u64>,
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
            Err(rustix::io::Errno::XDEV) => copy_across(&parent, base, &into, limits, left),
            Err(err) => Err(format!("cannot be moved: {err}")),
        }
    }

    /// Copies the file from its own handle when the work directory is on
    /// another file system, then unlinks the guest's entry.
    ///
    /// The unlink removes whatever the name holds by then: if the guest
    /// swapped in a link, only the link goes.
    ///
    /// # Errors
    ///
    /// Returns a message when the file is a link or not a regular file, the
    /// copy fails or is stopped by the limits, or the entry cannot be
    /// unlinked.
    pub(super) fn copy_across(
        parent: &OwnedFd,
        base: &OsStr,
        into: &OwnedFd,
        limits: &CopyLimits,
        left: &mut Option<u64>,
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
        bounded_copy(&mut source, &mut target, limits, left)?;
        target
            .sync_all()
            .map_err(|e| format!("cannot be copied: {e}"))?;
        rustix::fs::unlinkat(parent, base, AtFlags::empty())
            .map_err(|e| format!("cannot be removed from the guest's scratch: {e}"))
    }
}

#[cfg(windows)]
mod platform {
    //! Held handles that never follow a reparse point and cannot be renamed.

    use super::{bounded_copy, CopyLimits};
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
    /// A folder is also held without write sharing: turning a folder into a
    /// junction takes a handle that can write it, so the guest cannot do that
    /// to a folder on the path between holding it and opening what is
    /// inside. Creating files inside needs no such handle, so this does not
    /// get in the guest's way; a guest that holds one fails the take.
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
        let share = if folder {
            FILE_SHARE_READ
        } else {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        };
        let file = OpenOptions::new()
            .read(true)
            .share_mode(share)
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

    /// Copies `root/parts.../base` into `folder/base` from a held handle,
    /// then removes the guest's entry.
    ///
    /// # Arguments
    ///
    /// * `root` - The pinned cache directory.
    /// * `parts` - The folders between `root` and the file.
    /// * `base` - The file's name.
    /// * `folder` - The host folder to copy it into.
    /// * `limits` - The acquire's cancel flag.
    /// * `left` - Bytes the copy may still write.
    ///
    /// # Errors
    ///
    /// Returns a message when any step is a reparse point, the file is not
    /// a regular file, the copy fails or is stopped by the limits, or the
    /// entry cannot be removed.
    pub(super) fn take(
        root: &Path,
        parts: &[&OsStr],
        base: &OsStr,
        folder: &Path,
        limits: &CopyLimits,
        left: &mut Option<u64>,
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
        // Every folder was a plain folder when it was held; checked again
        // now that the file under them is held too, so a folder turned into
        // a junction in between is caught before anything is read.
        for held_folder in &held {
            let attributes = held_folder
                .metadata()
                .map_err(|e| format!("cannot be read: {e}"))?
                .file_attributes();
            if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err("is reached through a link".into());
            }
        }
        let mut target = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(folder.join(base))
            .map_err(|e| format!("cannot be copied: {e}"))?;
        bounded_copy(&mut source, &mut target, limits, left)?;
        target
            .sync_all()
            .map_err(|e| format!("cannot be copied: {e}"))?;
        // The file handle shares no delete, so it is let go first. The
        // folders stay held, so the name still sits in the folder that was
        // checked; a link swapped in meanwhile is removed, not followed.
        drop(source);
        std::fs::remove_file(&path)
            .map_err(|e| format!("cannot be removed from the guest's scratch: {e}"))?;
        drop(held);
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        //! Asks NTFS directly whether a guest could turn a folder the host
        //! holds into a junction, through each kind of handle it could open.
        // Test-only FFI: std cannot open a folder with attribute access only
        // or set a reparse point, which is exactly what is checked here.
        #![allow(unsafe_code)]

        use super::{hold, take};
        use crate::host::fetched_files::CopyLimits;
        use std::ffi::{c_void, OsStr};
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::fs::MetadataExt;
        use std::path::Path;
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            OPEN_EXISTING,
        };
        use windows_sys::Win32::System::IO::DeviceIoControl;

        /// `FILE_WRITE_DATA` (`FILE_ADD_FILE` on a folder).
        const FILE_WRITE_DATA: u32 = 0x0002;
        /// `FILE_READ_ATTRIBUTES`.
        const FILE_READ_ATTRIBUTES: u32 = 0x0080;
        /// `FILE_WRITE_ATTRIBUTES`, which sharing modes do not govern.
        const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
        /// `GENERIC_READ`.
        const GENERIC_READ: u32 = 0x8000_0000;
        /// `GENERIC_WRITE`.
        const GENERIC_WRITE: u32 = 0x4000_0000;
        /// `FSCTL_SET_REPARSE_POINT`.
        const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
        /// `IO_REPARSE_TAG_MOUNT_POINT`: a junction.
        const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
        /// `ERROR_SHARING_VIOLATION`.
        const ERROR_SHARING_VIOLATION: i32 = 32;

        /// A raw folder handle, closed on drop.
        struct Raw(
            /// What `CreateFileW` returned; valid until the drop.
            HANDLE,
        );

        impl Drop for Raw {
            fn drop(&mut self) {
                // SAFETY: the handle came from a successful `CreateFileW`
                // and is closed once, here.
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }

        /// `path` as a NUL-terminated UTF-16 string.
        fn wide(path: &Path) -> Vec<u16> {
            path.as_os_str().encode_wide().chain(Some(0)).collect()
        }

        /// Opens the folder at `path` itself (never a junction's target)
        /// with `access`, sharing everything, as a guest might.
        fn open(path: &Path, access: u32) -> std::io::Result<Raw> {
            let name = wide(path);
            // SAFETY: `name` is NUL-terminated and outlives the call; the
            // other pointers are null, which `CreateFileW` accepts.
            let handle = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    access,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                    std::ptr::null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(Raw(handle))
            }
        }

        /// Tries to turn the (empty) folder behind `folder` into a junction
        /// to `target`.
        fn make_junction(folder: &Raw, target: &Path) -> std::io::Result<()> {
            let mut names: Vec<u16> = r"\??\"
                .encode_utf16()
                .chain(target.as_os_str().encode_wide())
                .collect();
            let substitute = u16::try_from(names.len() * 2).unwrap();
            // The substitute name's NUL, then an empty print name and its NUL.
            names.extend([0, 0]);
            let path: Vec<u8> = names.iter().flat_map(|unit| unit.to_le_bytes()).collect();
            let data = u16::try_from(8 + path.len()).unwrap();
            let mut buffer = Vec::new();
            buffer.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
            buffer.extend(data.to_le_bytes());
            buffer.extend(0_u16.to_le_bytes());
            buffer.extend(0_u16.to_le_bytes());
            buffer.extend(substitute.to_le_bytes());
            buffer.extend((substitute + 2).to_le_bytes());
            buffer.extend(0_u16.to_le_bytes());
            buffer.extend(path);
            let mut returned = 0_u32;
            // SAFETY: `buffer` is a complete mount-point reparse buffer that
            // outlives the call; no output buffer or overlapped I/O is used.
            let ok = unsafe {
                DeviceIoControl(
                    folder.0,
                    FSCTL_SET_REPARSE_POINT,
                    buffer.as_ptr().cast::<c_void>(),
                    u32::try_from(buffer.len()).unwrap(),
                    std::ptr::null_mut(),
                    0,
                    &mut returned,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        }

        /// Whether the entry at `path` is itself a reparse point.
        fn is_junction(path: &Path) -> bool {
            std::fs::symlink_metadata(path)
                .map(|meta| meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
                .unwrap_or(false)
        }

        #[test]
        fn a_held_folder_cannot_be_turned_into_a_junction() {
            let scratch = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();

            // Control: an empty folder nobody holds can be made a junction,
            // so the refusals below come from the hold, not the machine.
            let free = scratch.path().join("free");
            std::fs::create_dir(&free).unwrap();
            make_junction(
                &open(&free, GENERIC_READ | GENERIC_WRITE).unwrap(),
                outside.path(),
            )
            .unwrap();
            assert!(is_junction(&free));
            // What an attribute-only handle can do on a free folder, for the
            // log: it tells whether NTFS needs more than attribute access.
            let free_attributes = scratch.path().join("free-attributes");
            std::fs::create_dir(&free_attributes).unwrap();
            let attributes_only = open(
                &free_attributes,
                FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES,
            )
            .and_then(|raw| make_junction(&raw, outside.path()));
            eprintln!("attribute-only junction on a free folder: {attributes_only:?}");

            let held_path = scratch.path().join("held");
            std::fs::create_dir(&held_path).unwrap();
            let held = hold(&held_path, true).unwrap();
            for access in [FILE_WRITE_DATA, GENERIC_WRITE, GENERIC_READ | GENERIC_WRITE] {
                let err = open(&held_path, access).err().unwrap_or_else(|| {
                    panic!("a write handle ({access:#x}) opened on a held folder")
                });
                assert_eq!(
                    err.raw_os_error(),
                    Some(ERROR_SHARING_VIOLATION),
                    "{access:#x}: {err}"
                );
            }
            if let Ok(raw) = open(&held_path, FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES) {
                let made = make_junction(&raw, outside.path());
                assert!(
                    made.is_err(),
                    "an attribute-only handle turned a held folder into a junction"
                );
            }
            assert!(!is_junction(&held_path));
            // The guest still writes inside a held folder.
            std::fs::write(held_path.join("new.m4b"), b"audio").unwrap();
            drop(held);
        }

        #[test]
        fn a_take_refuses_a_folder_that_is_a_junction() {
            let scratch = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            let dest = tempfile::tempdir().unwrap();
            std::fs::write(outside.path().join("book.m4b"), b"host only").unwrap();
            let linked = scratch.path().join("sub");
            std::fs::create_dir(&linked).unwrap();
            make_junction(
                &open(&linked, GENERIC_READ | GENERIC_WRITE).unwrap(),
                outside.path(),
            )
            .unwrap();

            let err = take(
                scratch.path(),
                &[OsStr::new("sub")],
                OsStr::new("book.m4b"),
                dest.path(),
                &CopyLimits::default(),
                &mut None,
            )
            .unwrap_err();
            assert!(err.contains("link"), "{err}");
            assert!(!dest.path().join("book.m4b").exists());
            assert_eq!(
                std::fs::read(outside.path().join("book.m4b")).unwrap(),
                b"host only"
            );
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::platform::copy_across;
    use super::CopyLimits;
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

        let limits = CopyLimits::default();
        copy_across(&parent, OsStr::new("book.m4b"), &target, &limits, &mut None).unwrap();
        assert_eq!(
            std::fs::read(into.path().join("book.m4b")).unwrap(),
            b"audio"
        );
        // The guest's entry is gone once copied.
        assert!(!from.path().join("book.m4b").exists());
        // The host copy is never overwritten.
        std::fs::write(from.path().join("book.m4b"), b"again").unwrap();
        let err =
            copy_across(&parent, OsStr::new("book.m4b"), &target, &limits, &mut None).unwrap_err();
        assert!(err.contains("cannot be copied"), "{err}");

        let secret = into.path().join("secret");
        std::fs::write(&secret, b"host only").unwrap();
        std::os::unix::fs::symlink(&secret, from.path().join("link")).unwrap();
        let err =
            copy_across(&parent, OsStr::new("link"), &target, &limits, &mut None).unwrap_err();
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
            let err =
                copy_across(&parent, OsStr::new("pipe"), &target, &limits, &mut None).unwrap_err();
            assert!(err.contains("regular file"), "{err}");
        }

        std::fs::create_dir(from.path().join("dir")).unwrap();
        let err = copy_across(&parent, OsStr::new("dir"), &target, &limits, &mut None).unwrap_err();
        assert!(err.contains("regular file"), "{err}");
    }
}

#[cfg(test)]
mod copy_tests {
    use super::{bounded_copy, CopyLimits, COPY_CHUNK};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    #[test]
    fn a_copy_charges_its_bytes_and_stops_at_the_budget_or_on_cancel() {
        let limits = CopyLimits::default();
        let body = vec![7_u8; COPY_CHUNK + 5];
        let mut out = Vec::new();
        let mut left = Some(u64::try_from(body.len()).unwrap() + 1);
        bounded_copy(&mut body.as_slice(), &mut out, &limits, &mut left).unwrap();
        assert_eq!((out, left), (body.clone(), Some(1)));

        let mut left = Some(4);
        let err =
            bounded_copy(&mut body.as_slice(), &mut Vec::new(), &limits, &mut left).unwrap_err();
        assert!(err.contains("remaining scratch"), "{err}");

        let mut out = Vec::new();
        bounded_copy(&mut body.as_slice(), &mut out, &limits, &mut None).unwrap();
        assert_eq!(out.len(), body.len());

        let cancelled = CopyLimits {
            cancel: Some(Arc::new(AtomicBool::new(true))),
            max_bytes: None,
        };
        let mut out = Vec::new();
        let err = bounded_copy(&mut body.as_slice(), &mut out, &cancelled, &mut None).unwrap_err();
        assert!(err.contains("cancelled"), "{err}");
        assert!(out.is_empty());
    }
}
