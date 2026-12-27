//! Path resolution for programs that run in a jail.
//!
//! A Windows AppContainer may not ask which drive a file is on, so
//! [`std::fs::canonicalize`] fails there for every path, readable or not.
//! [`canonicalize`] works in and out of one. Hosts, helpers and native plugins
//! all check that a path stays in its folder this way, so they share it here;
//! plugins reach it as `bookclerk_plugin_sdk::canonicalize`.
//!
//! This crate depends on no other Bookclerk crate.

use std::path::{Path, PathBuf};

/// [`std::fs::canonicalize`] that also works inside a Windows AppContainer.
///
/// On Windows, `canonicalize` asks the mount manager for the DOS drive letter
/// (`VOLUME_NAME_DOS`), which an AppContainer token may not query, so every
/// path fails with "Access is denied" even when the file is readable. The
/// fallback resolves the volume-relative final path from the open handle,
/// re-attaches the caller's drive, and accepts it only when it opens as the
/// very same file (volume serial + file index); otherwise the original error
/// stands. `GetFinalPathNameByHandleW` follows reparse points; a junction to
/// another volume yields a different identity and falls back to the original
/// error. Callers that later reopen the returned path by name (rather than by
/// the handle used here) still see the usual TOCTOU gap — this helper proves
/// identity at the moment of canonicalize, not at a later open.
///
/// # Errors
///
/// Returns the [`std::fs::canonicalize`] error when the path cannot be
/// resolved (or, on Windows, cannot be proven identical by handle).
pub fn canonicalize(path: &Path) -> std::io::Result<PathBuf> {
    match std::fs::canonicalize(path) {
        #[cfg(windows)]
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            windows_final_path::same_drive(path).ok_or(err)
        }
        other => other,
    }
}

/// Handle-based final-path resolution for [`canonicalize`].
#[cfg(windows)]
#[allow(unsafe_code)] // Win32 file-identity and final-path queries.
mod windows_final_path {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Component, Path, PathBuf, Prefix};

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, GetFinalPathNameByHandleW, BY_HANDLE_FILE_INFORMATION,
        FILE_FLAG_BACKUP_SEMANTICS, VOLUME_NAME_NONE,
    };

    /// Opens `path` (file or directory) without requesting data access.
    fn open(path: &Path) -> Option<std::fs::File> {
        std::fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(path)
            .ok()
    }

    /// Volume serial and file index: equal on both handles means one file.
    fn identity(file: &std::fs::File) -> Option<(u32, u32, u32)> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open for the duration of the call.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
        Some((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }

    /// `\\?\<drive>:` + the handle's volume-relative final path, if it is
    /// provably the same file as `path`.
    pub(super) fn same_drive(path: &Path) -> Option<PathBuf> {
        let absolute = std::path::absolute(path).ok()?;
        let drive = match absolute.components().next()? {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
                _ => return None,
            },
            _ => return None,
        };
        let file = open(&absolute)?;
        let mut buf = vec![0u16; 512];
        loop {
            // SAFETY: `buf` is a live writable buffer and the handle is open.
            let len = unsafe {
                GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut buf, VOLUME_NAME_NONE)
            } as usize;
            if len == 0 {
                return None;
            }
            if len < buf.len() {
                buf.truncate(len);
                break;
            }
            buf.resize(len + 1, 0);
        }
        let rest = std::ffi::OsString::from_wide(&buf);
        let mut resolved = std::ffi::OsString::from(format!(r"\\?\{}:", char::from(drive)));
        resolved.push(rest);
        let resolved = PathBuf::from(resolved);
        let same = identity(&file)? == identity(&open(&resolved)?)?;
        same.then_some(resolved)
    }
}

#[cfg(test)]
// Test code: a failed step should panic, which needs no `# Panics` section.
#[allow(clippy::expect_used, clippy::missing_panics_doc)]
mod tests {
    use super::canonicalize;

    #[test]
    fn it_answers_as_the_standard_library_does() {
        let dir = tempfile::tempdir().expect("folder");
        let file = dir.path().join("book.mp3");
        std::fs::write(&file, b"audio").expect("file");
        for path in [dir.path(), file.as_path()] {
            assert_eq!(
                canonicalize(path).expect("resolved"),
                std::fs::canonicalize(path).expect("resolved by std")
            );
        }
        let missing = canonicalize(&dir.path().join("missing")).expect_err("missing");
        assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
    }

    // `std` fails in an AppContainer only, so this calls the fallback itself;
    // `bookclerk-jail` tests the whole function in a real one.
    #[cfg(windows)]
    #[test]
    fn the_fallback_names_the_same_file() {
        let dir = tempfile::tempdir().expect("folder");
        let file = dir.path().join("book.mp3");
        std::fs::write(&file, b"audio").expect("file");
        for path in [dir.path(), file.as_path()] {
            assert_eq!(
                super::windows_final_path::same_drive(path).expect("resolved"),
                std::fs::canonicalize(path).expect("resolved by std")
            );
        }
        assert!(super::windows_final_path::same_drive(&dir.path().join("missing")).is_none());
    }
}
