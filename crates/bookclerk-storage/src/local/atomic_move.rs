//! Same-filesystem rename that claims the destination only while it is vacant.

use std::{io, path::Path};

/// Atomically moves `from` to `to` if the destination name is vacant.
///
/// # Errors
///
/// Returns the OS error if the destination exists, the two names are on
/// different filesystems, or the filesystem cannot perform an exclusive rename.
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
#[allow(unsafe_code)]
pub(super) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: Both strings are NUL-terminated and live through the syscall.
    // AT_FDCWD resolves relative paths against the current working directory.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_vendor = "apple")]
    // SAFETY: Both strings are NUL-terminated and live through the call.
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };

    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Atomically moves `from` to `to` if the destination name is vacant.
///
/// # Errors
///
/// Returns the OS error if the destination exists, the names are on different
/// volumes, or Windows refuses the move.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(super) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    /// Encodes a native Windows path for Win32, rejecting embedded NULs.
    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "NUL in path"));
        }
        wide.push(0);
        Ok(wide)
    }

    let from = wide(from)?;
    let to = wide(to)?;
    // SAFETY: Both buffers contain NUL-terminated wide paths and outlive the
    // call. Zero flags leave replacement and cross-volume copying disabled.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Returns an unsupported-operation error before modifying either name.
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    windows
)))]
pub(super) fn rename_noreplace(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "atomic no-clobber rename is unavailable on this platform",
    ))
}

#[cfg(all(
    test,
    any(
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple",
        windows
    )
))]
mod tests {
    //! Exercise the native rename against two names on the same volume.

    use super::*;
    use std::fs;

    #[test]
    fn moves_to_an_absent_destination() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let from = dir.path().join("source");
        let to = dir.path().join("destination");
        fs::write(&from, b"original")?;

        rename_noreplace(&from, &to)?;

        assert!(!from.try_exists()?);
        assert_eq!(fs::read(to)?, b"original");
        Ok(())
    }

    #[test]
    fn preserves_both_files_when_destination_exists() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let from = dir.path().join("source");
        let to = dir.path().join("destination");
        fs::write(&from, b"original")?;
        fs::write(&to, b"winner")?;

        let result = rename_noreplace(&from, &to);

        assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::AlreadyExists));
        assert_eq!(fs::read(from)?, b"original");
        assert_eq!(fs::read(to)?, b"winner");
        Ok(())
    }
}
