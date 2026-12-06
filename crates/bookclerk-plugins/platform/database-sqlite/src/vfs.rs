//! A SQLite VFS that truncates journal files instead of deleting them.
//!
//! The jailed sqlite guest holds file-level grants for the library file and
//! its `-journal`, `-wal` and `-shm` sidecars, not for the directory around
//! them, so it may write those files but never unlink them. SQLite deletes
//! sidecars in a few places: the rollback journal when a connection switches
//! to WAL or rolls back a hot journal in DELETE mode, and the `-wal` / `-shm`
//! pair when the last connection closes. The journal deletes go through the
//! VFS's `xDelete` and would fail with `SQLITE_IOERR_DELETE` inside the
//! jail. Library connections also set [`persist_wal`], so the close keeps
//! `-wal` (truncated) and `-shm` rather than deleting them.
//!
//! This VFS is the platform default VFS with one method replaced: `xDelete`
//! truncates a `-journal`, `-wal` or `-shm` sidecar to zero bytes and syncs
//! it, and hands any other path (a super-journal, say) to the default VFS's
//! own `xDelete`. SQLite treats a zero-length
//! journal, WAL or shared-memory file the same as a missing one (its
//! `xAccess` reports an empty file as absent, and a new first connection
//! re-initializes an empty `-shm`), so nothing else changes. Every other
//! method, and the default VFS's private `pAppData`, is copied unchanged.

// Registering a VFS is a C API over raw pointers; this module is the only
// place the crate crosses it.
#![allow(unsafe_code)]

use std::ffi::{c_char, c_int, CStr};
use std::path::Path;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::OnceLock;

use rusqlite::ffi;

/// Name the VFS is registered under; pass it to `open_with_flags_and_vfs`.
pub(crate) const NAME: &CStr = c"bookclerk-truncate";

/// The default VFS this one copies; SQLite keeps it registered for the life
/// of the process. Null until [`register`] runs.
static BASE: AtomicPtr<ffi::sqlite3_vfs> = AtomicPtr::new(std::ptr::null_mut());

/// Registration outcome, computed once per process.
static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();

/// Registers the truncating VFS (once per process) and reports whether it is available.
///
/// # Errors
///
/// Returns a message when SQLite cannot initialize, has no default VFS, or
/// refuses the registration. Callers must then refuse to open the library
/// rather than fall back to a VFS that unlinks files.
pub(crate) fn ensure_registered() -> Result<(), String> {
    REGISTERED.get_or_init(register).clone()
}

/// Copies the default VFS, swaps in [`truncate_delete`] and registers the copy.
///
/// # Errors
///
/// See [`ensure_registered`].
fn register() -> Result<(), String> {
    // SAFETY: `sqlite3_initialize` is safe to call at any time and from any
    // thread. `sqlite3_vfs_find(NULL)` returns the default VFS, which SQLite
    // keeps for the life of the process; it is only read here. The copy is
    // leaked so the registered struct, and the static name it points to,
    // outlive every connection, as `sqlite3_vfs_register` requires.
    unsafe {
        let rc = ffi::sqlite3_initialize();
        if rc != ffi::SQLITE_OK {
            return Err(format!("sqlite3_initialize failed ({rc})"));
        }
        let base = ffi::sqlite3_vfs_find(std::ptr::null());
        if base.is_null() {
            return Err("SQLite has no default VFS".into());
        }
        BASE.store(base, Ordering::Release);
        let mut vfs = *base;
        vfs.pNext = std::ptr::null_mut();
        vfs.zName = NAME.as_ptr();
        vfs.xDelete = Some(truncate_delete);
        let vfs = Box::into_raw(Box::new(vfs));
        let rc = ffi::sqlite3_vfs_register(vfs, 0);
        if rc != ffi::SQLITE_OK {
            drop(Box::from_raw(vfs));
            return Err(format!("sqlite3_vfs_register failed ({rc})"));
        }
    }
    Ok(())
}

/// `xDelete`: truncate `name` to zero bytes instead of unlinking it.
///
/// Answers `SQLITE_IOERR_DELETE_NOENT` for a missing file, which SQLite
/// treats as already deleted, and `SQLITE_IOERR_DELETE` when the file cannot
/// be opened for writing or truncated.
///
/// # Safety
///
/// SQLite calls this with a NUL-terminated path (or NULL): UTF-8 on
/// Windows, any bytes on Unix.
unsafe extern "C" fn truncate_delete(
    _vfs: *mut ffi::sqlite3_vfs,
    name: *const c_char,
    sync_dir: c_int,
) -> c_int {
    if name.is_null() {
        return ffi::SQLITE_IOERR_DELETE;
    }
    // SAFETY: SQLite passes a valid NUL-terminated string that lives for the call.
    let bytes = unsafe { CStr::from_ptr(name) }.to_bytes();
    if !is_sidecar(bytes) {
        // SAFETY: `BASE` is the default VFS `register` copied, alive for the
        // process; its `xDelete` takes the same arguments SQLite gave us.
        return unsafe { base_delete(name, sync_dir) };
    }
    let Some(path) = sidecar_path(bytes) else {
        return ffi::SQLITE_IOERR_DELETE;
    };
    match truncate_file(path) {
        Ok(true) => ffi::SQLITE_OK,
        Ok(false) => ffi::SQLITE_IOERR_DELETE_NOENT,
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "sqlite could not truncate a journal file");
            ffi::SQLITE_IOERR_DELETE
        }
    }
}

/// True for the sidecars the jail grants (`-journal`, `-wal`, `-shm`).
///
/// Matches raw bytes: a Unix path need not be UTF-8.
fn is_sidecar(path: &[u8]) -> bool {
    [b"-journal".as_slice(), b"-wal", b"-shm"]
        .iter()
        .any(|suffix| path.ends_with(suffix))
}

/// The path SQLite named, from its bytes.
///
/// Unix paths are bytes and are taken as they are. Windows SQLite passes
/// UTF-8; anything else gives `None`.
fn sidecar_path(bytes: &[u8]) -> Option<&Path> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Some(Path::new(std::ffi::OsStr::from_bytes(bytes)))
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(bytes).ok().map(Path::new)
    }
}

/// Deletes `name` through the default VFS.
///
/// # Safety
///
/// `name` is the NUL-terminated path SQLite passed to [`truncate_delete`].
unsafe fn base_delete(name: *const c_char, sync_dir: c_int) -> c_int {
    let base = BASE.load(Ordering::Acquire);
    if base.is_null() {
        return ffi::SQLITE_IOERR_DELETE;
    }
    // SAFETY: `base` is SQLite's default VFS, registered for the process.
    match unsafe { (*base).xDelete } {
        // SAFETY: the default VFS's own method, called as SQLite would.
        Some(delete) => unsafe { delete(base, name, sync_dir) },
        None => ffi::SQLITE_IOERR_DELETE,
    }
}

/// Truncates `path` to zero bytes and syncs it.
///
/// The sync makes the truncation durable before SQLite relies on it, as it
/// would rely on a delete (a DELETE-mode commit is the journal's removal).
///
/// # Returns
///
/// `false` when the file does not exist.
///
/// # Errors
///
/// Returns the I/O error when the file exists but cannot be opened for
/// writing, truncated or synced.
fn truncate_file(path: &Path) -> std::io::Result<bool> {
    let file = match std::fs::OpenOptions::new().write(true).open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    file.set_len(0)?;
    file.sync_all()?;
    Ok(true)
}

/// Keeps the `-wal` and `-shm` files when this connection is the last to
/// close (`SQLITE_FCNTL_PERSIST_WAL`).
///
/// Without it the last close deletes both, which the jail forbids. With it
/// SQLite truncates the WAL to the connection's `journal_size_limit`
/// instead, and the shared-memory file stays, so a later read-only open (a
/// migration preview) finds both sidecars.
///
/// # Errors
///
/// Returns the engine error when the file control is refused.
pub(crate) fn persist_wal(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    let mut on: c_int = 1;
    // SAFETY: `handle` is the live connection `conn` owns, used only for the
    // duration of this call; the file control reads and writes one `c_int`
    // that outlives the call.
    let rc = unsafe {
        ffi::sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_PERSIST_WAL,
            std::ptr::from_mut(&mut on).cast(),
        )
    };
    if rc == ffi::SQLITE_OK {
        Ok(())
    } else {
        Err(rusqlite::Error::SqliteFailure(
            ffi::Error::new(rc),
            Some("SQLITE_FCNTL_PERSIST_WAL refused".into()),
        ))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn delete_truncates_and_a_missing_file_is_already_deleted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("x.db-journal");
        std::fs::write(&path, b"journal").expect("write");
        assert!(super::truncate_file(&path).expect("truncate"));
        assert_eq!(std::fs::metadata(&path).expect("still there").len(), 0);
        assert!(!super::truncate_file(&dir.path().join("missing")).expect("missing"));
        assert!(super::is_sidecar(b"/x/library.db-wal"));
        assert!(super::is_sidecar(b"/x/library.db-shm"));
        assert!(super::is_sidecar(b"/x/library.db-journal"));
        assert!(!super::is_sidecar(b"/x/library.db-mj01ABCDEF"));
        assert!(!super::is_sidecar(b"/x/library.db"));
        super::ensure_registered().expect("register");
        super::ensure_registered().expect("second call reuses the registration");
    }

    /// A Unix path that is not UTF-8 still has its journal truncated.
    #[cfg(unix)]
    #[test]
    fn a_journal_on_a_non_utf8_path_is_truncated() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let name = std::ffi::OsStr::from_bytes(b"lib\xff.db-journal");
        let path = dir.path().join(name);
        if std::fs::write(&path, b"journal").is_err() {
            // The filesystem refuses non-UTF-8 names (some macOS volumes).
            return;
        }
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).expect("no interior NUL");
        // SAFETY: a valid NUL-terminated path, as SQLite would pass.
        let rc = unsafe { super::truncate_delete(std::ptr::null_mut(), c_path.as_ptr(), 0) };
        assert_eq!(rc, rusqlite::ffi::SQLITE_OK);
        assert_eq!(std::fs::metadata(&path).expect("still there").len(), 0);
    }
}
