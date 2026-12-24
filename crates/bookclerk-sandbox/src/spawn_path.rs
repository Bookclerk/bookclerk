//! Validate program and argv path operands before `Command::new` / `.arg`.
//!
//! These helpers enforce runtime spawn safety properties where a real product
//! boundary exists: no interior NULs, absolute paths (or a single PATH lookup
//! name) when required, existing regular files after canonicalize, containment
//! under a trusted root, or equality with a known helper beside another binary.
//! Paths stay as [`PathBuf`] / [`OsStr`] end-to-end.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

/// Why a spawn path was rejected.
#[derive(Debug, thiserror::Error)]
pub enum SpawnPathError {
    /// Empty `OsStr` / path.
    #[error("spawn path is empty")]
    Empty,
    /// Interior NUL byte (or wide NUL on Windows).
    #[error("spawn path contains an interior NUL")]
    Nul,
    /// Relative path with separators (not a single PATH lookup name).
    #[error("spawn path must be absolute or a single PATH name: {}", .0.display())]
    NotAbsolute(PathBuf),
    /// Absolute path that is not a regular file when one is required.
    #[error("spawn path is not a file: {}", .0.display())]
    NotFile(PathBuf),
    /// Canonical path escapes the trusted root.
    #[error("spawn path {} escapes trusted root {}", .path.display(), .root.display())]
    OutsideRoot {
        /// Candidate path after normalization.
        path: PathBuf,
        /// Trusted directory the path must stay under.
        root: PathBuf,
    },
    /// `canonicalize` failed for an existing path that must resolve.
    #[error("could not canonicalize {}: {source}", .path.display())]
    Canonicalize {
        /// Path that failed to resolve.
        path: PathBuf,
        /// Underlying I/O error.
        source: std::io::Error,
    },
}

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

/// True when `s` contains an interior NUL that would truncate a C argv/`CreateProcess` string.
fn os_contains_nul(s: &OsStr) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        s.as_bytes().contains(&0)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        s.encode_wide().any(|c| c == 0)
    }
}

/// Rejects empty paths and interior NULs.
fn reject_empty_or_nul(path: &Path) -> Result<(), SpawnPathError> {
    if path.as_os_str().is_empty() {
        return Err(SpawnPathError::Empty);
    }
    if os_contains_nul(path.as_os_str()) {
        return Err(SpawnPathError::Nul);
    }
    Ok(())
}

/// True when `path` is a single normal component (PATH lookup), not a multi-segment relative path.
fn is_single_path_name(path: &Path) -> bool {
    let mut components = path.components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    )
}

/// Absolute path with no NUL, or a single PATH lookup name (`cargo`, `python3`).
///
/// Does not require the path to exist (useful for generated argv file operands).
/// Lexical `..` in an absolute spelling is allowed; callers that need a real
/// file should use [`require_spawn_executable`] (canonicalize).
///
/// Prefer not using this for operator-selected tools like `$CARGO` — those may
/// legitimately be relative (`./custom-cargo`). Use it when the product
/// contract is “absolute or PATH name” for a helper beside the host.
///
/// # Errors
///
/// Returns [`SpawnPathError`] when the path is empty, contains NUL, or is a
/// multi-component relative path.
pub fn require_absolute_or_name(path: &Path) -> Result<PathBuf, SpawnPathError> {
    reject_empty_or_nul(path)?;
    if path.is_absolute() || is_single_path_name(path) {
        return Ok(path.to_path_buf());
    }
    Err(SpawnPathError::NotAbsolute(path.to_path_buf()))
}

/// Like [`require_absolute_or_name`], but the path must be absolute (no PATH names).
///
/// # Errors
///
/// Returns [`SpawnPathError`] when the path is empty, contains NUL, or is not absolute.
pub fn require_absolute_spawn_path(path: &Path) -> Result<PathBuf, SpawnPathError> {
    reject_empty_or_nul(path)?;
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    Err(SpawnPathError::NotAbsolute(path.to_path_buf()))
}

/// Absolute existing regular file (or a single PATH name), with no interior NUL.
///
/// Absolute paths are canonicalized so symlink targets and lexical `..` resolve
/// to the file that will actually be executed. PATH lookup names are returned
/// as-is for the OS to resolve at spawn time.
///
/// Prefer [`require_existing_regular_file`] for configured/env worker paths that
/// must identify a real file (including cwd-relative `./bin`) and must not
/// authorize ambient PATH lookup for a bare name.
///
/// # Errors
///
/// Returns [`SpawnPathError`] when validation fails, canonicalize fails, or an
/// absolute path is not a regular file.
pub fn require_spawn_executable(path: &Path) -> Result<PathBuf, SpawnPathError> {
    let path = require_absolute_or_name(path)?;
    if path.is_absolute() {
        let canon = canonicalize(&path).map_err(|source| SpawnPathError::Canonicalize {
            path: path.clone(),
            source,
        })?;
        if !canon.is_file() {
            return Err(SpawnPathError::NotFile(canon));
        }
        return Ok(canon);
    }
    Ok(path)
}

/// Existing regular file after resolving relative paths against the process cwd.
///
/// Absolute and multi-component relative paths (`./worker`, `bin/tool`) are
/// accepted when they canonicalize to a regular file. A bare name is accepted
/// only when that name exists as a file under the current directory — never as
/// an ambient `PATH` lookup. Use this for media worker / jail path knobs that
/// historically required `path.is_file()`.
///
/// # Errors
///
/// Returns [`SpawnPathError`] when the path is empty/NUL, cannot be resolved, or
/// is not a regular file.
pub fn require_existing_regular_file(path: &Path) -> Result<PathBuf, SpawnPathError> {
    reject_empty_or_nul(path)?;
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        let cwd = std::env::current_dir().map_err(|source| SpawnPathError::Canonicalize {
            path: path.to_path_buf(),
            source,
        })?;
        cwd.join(path)
    };
    let canon = canonicalize(&absolute).map_err(|source| SpawnPathError::Canonicalize {
        path: absolute.clone(),
        source,
    })?;
    if !canon.is_file() {
        return Err(SpawnPathError::NotFile(canon));
    }
    Ok(canon)
}

/// Canonicalizes `path` and requires it to stay under canonical `root`.
///
/// When `path` does not exist yet, canonicalizes its parent and rejoins the
/// final component so generated files under a trusted session directory work.
///
/// # Errors
///
/// Returns [`SpawnPathError`] when the path is unsafe or escapes `root`.
pub fn require_under_root(path: &Path, root: &Path) -> Result<PathBuf, SpawnPathError> {
    let path = require_absolute_spawn_path(path)?;
    let root = require_absolute_spawn_path(root)?;
    let root_canon = canonicalize(&root).map_err(|source| SpawnPathError::Canonicalize {
        path: root.clone(),
        source,
    })?;
    let path_canon = match canonicalize(&path) {
        Ok(p) => p,
        Err(err) => {
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(SpawnPathError::Canonicalize {
                        path: path.clone(),
                        source: std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "refusing dangling or unresolvable symlink",
                        ),
                    });
                }
                Ok(_) => {
                    return Err(SpawnPathError::Canonicalize {
                        path: path.clone(),
                        source: err,
                    });
                }
                Err(meta_err) if meta_err.kind() != std::io::ErrorKind::NotFound => {
                    return Err(SpawnPathError::Canonicalize {
                        path: path.clone(),
                        source: meta_err,
                    });
                }
                Err(_) => {}
            }
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .ok_or_else(|| SpawnPathError::Canonicalize {
                    path: path.clone(),
                    source: err,
                })?;
            let parent_canon =
                canonicalize(parent).map_err(|source| SpawnPathError::Canonicalize {
                    path: parent.to_path_buf(),
                    source,
                })?;
            let name = path
                .file_name()
                .ok_or_else(|| SpawnPathError::NotAbsolute(path.clone()))?;
            parent_canon.join(name)
        }
    };
    if !path_canon.starts_with(&root_canon) {
        return Err(SpawnPathError::OutsideRoot {
            path: path_canon,
            root: root_canon,
        });
    }
    Ok(path_canon)
}

/// Accepts `path` when it equals `beside`'s sibling named `helper_name`, or is an
/// absolute existing file (env override).
///
/// Equality with the beside-host helper is the preferred product path. Absolute
/// env overrides still require [`require_spawn_executable`]; that is an
/// explicit operator trust decision, not proof the binary is safe.
///
/// Bare PATH names (single component, non-absolute) are rejected for this API
/// unless they match the beside-host helper. Callers that intentionally want
/// PATH lookup must use [`require_absolute_or_name`] / [`require_spawn_executable`]
/// directly.
///
/// # Errors
///
/// Returns [`SpawnPathError`] when validation fails.
pub fn require_helper_beside_or_absolute(
    path: &Path,
    helper_name: &str,
    beside: Option<&Path>,
) -> Result<PathBuf, SpawnPathError> {
    // Prefer beside match on the raw path before absolute-only enforcement so
    // `dir/bookclerk-workerd` next to the host still works.
    if let Some(beside) = beside {
        if let Some(dir) = beside.parent() {
            let expected = dir.join(helper_name);
            if path == expected {
                return require_spawn_executable(path);
            }
            if path.is_absolute() {
                if let (Ok(left), Ok(right)) = (canonicalize(path), canonicalize(&expected)) {
                    if left == right {
                        return require_spawn_executable(path);
                    }
                }
            }
        }
    }
    // Env override contract: absolute existing file only (no bare PATH names).
    let path = require_absolute_spawn_path(path)?;
    require_spawn_executable(&path)
}

/// The running executable where it is installed, following a link to it.
///
/// A host is often started through a link on the `PATH`, such as
/// `/usr/local/bin/bookclerk`, while its helpers sit beside the real file.
/// Linux and Windows already report the real file or have no such links;
/// macOS reports the path the process was started by. So this resolves the
/// path on Unix, and callers look for helpers beside the result
/// ([`helper_search_dirs`]).
///
/// # Returns
///
/// The executable's real path, or the path the system reports when it can't
/// be resolved (a file replaced while it runs).
///
/// # Errors
///
/// Returns the error of [`std::env::current_exe`].
pub fn current_host_exe() -> std::io::Result<PathBuf> {
    std::env::current_exe().map(resolve_exe)
}

/// `exe` with every link in it followed, or `exe` itself on Windows (whose
/// canonical paths carry a `\\\\?\\` prefix) and when it can't be resolved.
fn resolve_exe(exe: PathBuf) -> PathBuf {
    if cfg!(windows) {
        return exe;
    }
    canonicalize(&exe).unwrap_or(exe)
}

/// Directories a host searches for a helper it ships beside itself.
///
/// The first entry is always the directory holding `exe`. When `exe` is a
/// test binary that Cargo placed below its profile directory, the profile
/// directory (where Cargo puts the workspace's binaries, helpers included)
/// follows. Cargo has used two layouts for test binaries:
///
/// * `<profile>/deps/<test>-<hash>` (up to Rust 1.99).
/// * `<profile>/build/<package>/<hash>/out/<test>-<hash>` (from Rust 1.100).
///
/// Only these exact shapes add the profile directory, so an installed host
/// still finds helpers only beside itself. The desktop app's installed
/// packages are the one other shape: its runtime directories
/// ([`packaged_runtime_dirs`]) follow. The result names directories;
/// callers still validate any helper they find in them.
///
/// # Arguments
///
/// * `exe` - Path of the running executable, usually [`current_host_exe`].
///
/// # Returns
///
/// Directories nearest first: beside `exe`, then the Cargo profile directory
/// or the desktop app's runtime directories when `exe` has one of those
/// shapes. Empty when `exe` has no parent.
#[must_use]
pub fn helper_search_dirs(exe: &Path) -> Vec<PathBuf> {
    let Some(dir) = exe.parent() else {
        return Vec::new();
    };
    let mut dirs = vec![dir.to_path_buf()];
    if let Some(profile) = cargo_test_profile_dir(dir) {
        dirs.push(profile.to_path_buf());
    }
    dirs.extend(packaged_runtime_dirs(exe));
    dirs
}

/// The desktop app's executable name, without the platform suffix.
const DESKTOP_EXE_STEM: &str = "bookclerk-desktop";

/// The desktop app's product name, which names its resource directory in a
/// Linux package (`/usr/lib/<product>`, `usr/lib/<product>` in an AppImage).
const DESKTOP_PRODUCT_NAME: &str = "Bookclerk";

/// The folder inside the desktop app's resources that holds the host's
/// runtime: its helper binaries, `workerd`, the bundled platform plugins
/// (`plugins/`) and the web app (`ui/dist`).
pub const DESKTOP_RUNTIME_DIR: &str = "runtime";

/// Where an installed desktop app keeps the host's runtime, relative to its
/// executable.
///
/// The desktop app's packages cannot put the helpers beside the executable
/// on every platform: a Linux package installs the executable in `/usr/bin`
/// and its resources in `/usr/lib/<product>`, and a macOS app keeps them in
/// `Contents/Resources`. So for an executable named `bookclerk-desktop` this
/// names the [`DESKTOP_RUNTIME_DIR`] folder in each of those resource
/// directories (and beside the executable, as Windows installs it). Any
/// other executable gets none, so the daemon and CLI still find helpers only
/// beside themselves.
///
/// Every candidate is a fixed path relative to the executable, never taken
/// from the environment or the working directory: whoever can write there
/// can already replace the executable. Callers check what they find.
///
/// # Arguments
///
/// * `exe` - Path of the running executable, usually [`current_host_exe`].
///
/// # Returns
///
/// The candidate directories, nearest first, whether or not they exist.
/// Empty unless `exe` is the desktop app's executable.
#[must_use]
pub fn packaged_runtime_dirs(exe: &Path) -> Vec<PathBuf> {
    let is_desktop = exe.file_stem().is_some_and(|stem| stem == DESKTOP_EXE_STEM);
    let Some(dir) = exe.parent().filter(|_| is_desktop) else {
        return Vec::new();
    };
    let up = dir.parent().unwrap_or(dir);
    vec![
        // Windows: resources sit beside the executable.
        dir.join(DESKTOP_RUNTIME_DIR),
        // Linux .deb (`/usr/bin` -> `/usr/lib/<product>`) and AppImage.
        up.join("lib")
            .join(DESKTOP_PRODUCT_NAME)
            .join(DESKTOP_RUNTIME_DIR),
        // macOS: `Contents/MacOS` -> `Contents/Resources`.
        up.join("Resources").join(DESKTOP_RUNTIME_DIR),
    ]
}

/// The Cargo profile directory above `dir` when `dir` is where Cargo puts
/// test binaries (`<profile>/deps` or `<profile>/build/<package>/<hash>/out`).
fn cargo_test_profile_dir(dir: &Path) -> Option<&Path> {
    let name = dir.file_name()?;
    if name == "deps" {
        return dir.parent();
    }
    if name != "out" {
        return None;
    }
    // out -> <hash> -> <package> -> build -> <profile>
    let build = dir.parent()?.parent()?.parent()?;
    if build.file_name()? != "build" {
        return None;
    }
    build.parent()
}

/// Path passed to `CreateProcess`, `Command`, or a child that parses Win32 paths.
///
/// Windows canonical paths use the `\\?\` prefix. An AppContainer can open
/// that form for read and still be denied process creation
/// (`ERROR_ACCESS_DENIED`). Pinned `workerd` rejects the same prefix: its
/// filesystem parser treats `?` as the first component and aborts. The prefix
/// is removed only after callers have already canonicalized, so the Win32 path
/// names the same resolved file. Other platforms return `path` unchanged.
#[must_use]
pub fn create_process_path(path: &Path) -> PathBuf {
    strip_verbatim_prefix(path)
}

/// `\\?\` / `\\?\UNC\` → the Win32 path of an already-canonical file.
///
/// Non-Windows builds return `path` unchanged.
fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.as_os_str().to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn an_executable_started_through_a_link_is_found_where_it_is_installed() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let installed = root.join("runtime").join("bookclerk");
        std::fs::create_dir_all(root.join("runtime")).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(&installed, b"").unwrap();
        let link = root.join("bin").join("bookclerk");
        std::os::unix::fs::symlink(&installed, &link).unwrap();
        assert_eq!(resolve_exe(link), installed);
        // One that is gone keeps the path it had.
        let gone = root.join("bin").join("gone");
        assert_eq!(resolve_exe(gone.clone()), gone);
    }

    #[test]
    fn helper_search_dirs_stays_beside_an_installed_host() {
        let exe = Path::new("/opt/bookclerk/bin/bookclerkd");
        assert_eq!(
            helper_search_dirs(exe),
            vec![PathBuf::from("/opt/bookclerk/bin")]
        );
        // An `out` or `deps` directory that is not Cargo's adds nothing beyond
        // its own parent rule: `out` needs the full `build/<pkg>/<hash>` shape.
        let exe = Path::new("/srv/out/bookclerkd");
        assert_eq!(helper_search_dirs(exe), vec![PathBuf::from("/srv/out")]);
        let exe = Path::new("/srv/x/y/z/out/bookclerkd");
        assert_eq!(
            helper_search_dirs(exe),
            vec![PathBuf::from("/srv/x/y/z/out")]
        );
        assert!(helper_search_dirs(Path::new("/")).is_empty());
    }

    #[test]
    fn the_desktop_app_also_searches_its_packaged_runtime() {
        let exe = Path::new("/usr/bin/bookclerk-desktop");
        assert_eq!(
            helper_search_dirs(exe),
            vec![
                PathBuf::from("/usr/bin"),
                PathBuf::from("/usr/bin/runtime"),
                PathBuf::from("/usr/lib/Bookclerk/runtime"),
                PathBuf::from("/usr/Resources/runtime"),
            ]
        );
        let exe = Path::new("/Applications/Bookclerk.app/Contents/MacOS/bookclerk-desktop");
        assert!(packaged_runtime_dirs(exe).contains(&PathBuf::from(
            "/Applications/Bookclerk.app/Contents/Resources/runtime"
        )));
        #[cfg(windows)]
        {
            let exe = Path::new(r"C:\Program Files\Bookclerk\bookclerk-desktop.exe");
            assert_eq!(
                packaged_runtime_dirs(exe).first(),
                Some(&Path::new(r"C:\Program Files\Bookclerk").join("runtime"))
            );
        }
    }

    #[test]
    fn only_the_desktop_app_has_a_packaged_runtime() {
        for exe in [
            "/usr/bin/bookclerkd",
            "/usr/bin/bookclerk",
            "/usr/bin/bookclerk-desktop-helper",
            "/usr/bin/bookclerk-jail",
        ] {
            assert!(packaged_runtime_dirs(Path::new(exe)).is_empty(), "{exe}");
        }
        assert!(packaged_runtime_dirs(Path::new("bookclerk-desktop")).len() == 3);
        assert!(packaged_runtime_dirs(Path::new("/")).is_empty());
    }

    #[test]
    fn helper_search_dirs_reaches_the_profile_from_both_cargo_test_layouts() {
        let deps = Path::new("/w/target/debug/deps/smoke-0123abcd");
        assert_eq!(
            helper_search_dirs(deps),
            vec![
                PathBuf::from("/w/target/debug/deps"),
                PathBuf::from("/w/target/debug"),
            ]
        );
        let build =
            Path::new("/w/target/debug/build/bookclerk-plugin-e2e/99f21c02/out/smoke-99f21c02");
        assert_eq!(
            helper_search_dirs(build),
            vec![
                PathBuf::from("/w/target/debug/build/bookclerk-plugin-e2e/99f21c02/out"),
                PathBuf::from("/w/target/debug"),
            ]
        );
    }

    #[test]
    fn rejects_nul_and_relative_segments() {
        assert!(matches!(
            require_absolute_spawn_path(Path::new("a\0b")),
            Err(SpawnPathError::Nul)
        ));
        assert!(matches!(
            require_absolute_spawn_path(Path::new("rel/bin")),
            Err(SpawnPathError::NotAbsolute(_))
        ));
        assert!(require_absolute_or_name(Path::new("cargo")).is_ok());
    }

    #[test]
    fn spawn_executable_accepts_space_in_filename() {
        let dir = tempfile::tempdir().expect("tmpdir");
        let bin = dir.path().join("my helper");
        std::fs::write(&bin, b"x").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&bin).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&bin, perms).unwrap();
        }
        let got = require_spawn_executable(&bin).expect("space ok");
        assert_eq!(got, std::fs::canonicalize(&bin).unwrap());
    }

    #[test]
    fn under_root_accepts_child() {
        let root = tempfile::tempdir().expect("tmpdir");
        let child = root.path().join("workerd-config.capnp");
        std::fs::write(&child, b"x").expect("write");
        let got = require_under_root(&child, root.path()).expect("under root");
        assert_eq!(got, std::fs::canonicalize(&child).unwrap());
    }

    #[test]
    fn under_root_rejects_escape() {
        let root = tempfile::tempdir().expect("tmpdir");
        let other = tempfile::tempdir().expect("other");
        let escape = other.path().join("evil");
        std::fs::write(&escape, b"x").expect("write");
        assert!(matches!(
            require_under_root(&escape, root.path()),
            Err(SpawnPathError::OutsideRoot { .. })
        ));
    }

    #[test]
    fn under_root_rejects_dangling_symlink_leaf() {
        let root = tempfile::tempdir().expect("tmpdir");
        let outside = tempfile::tempdir().expect("outside");
        let target = outside.path().join("missing");
        let link = root.path().join("leaf");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&target, &link).unwrap();
        assert!(matches!(
            require_under_root(&link, root.path()),
            Err(SpawnPathError::Canonicalize { .. })
        ));
        assert!(!target.exists());
    }

    #[test]
    fn helper_beside_accepts_sibling_match() {
        let dir = tempfile::tempdir().expect("tmpdir");
        let host = dir.path().join("bookclerkd");
        let helper = dir.path().join("bookclerk-workerd");
        std::fs::write(&host, b"host").expect("write");
        std::fs::write(&helper, b"helper").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for p in [&host, &helper] {
                let mut perms = std::fs::metadata(p).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(p, perms).unwrap();
            }
        }
        let got = require_helper_beside_or_absolute(&helper, "bookclerk-workerd", Some(&host))
            .expect("beside ok");
        assert_eq!(got, std::fs::canonicalize(&helper).unwrap());
    }

    #[test]
    fn helper_absolute_override_requires_existing_file() {
        let dir = tempfile::tempdir().expect("tmpdir");
        let bin = dir.path().join("custom-workerd");
        std::fs::write(&bin, b"x").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&bin).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&bin, perms).unwrap();
        }
        let got = require_helper_beside_or_absolute(&bin, "bookclerk-workerd", None)
            .expect("absolute file");
        assert_eq!(got, std::fs::canonicalize(&bin).unwrap());

        let missing = dir.path().join("missing-bin");
        assert!(matches!(
            require_helper_beside_or_absolute(&missing, "bookclerk-workerd", None),
            Err(SpawnPathError::Canonicalize { .. })
        ));

        assert!(matches!(
            require_helper_beside_or_absolute(dir.path(), "bookclerk-workerd", None),
            Err(SpawnPathError::NotFile(_)) | Err(SpawnPathError::Canonicalize { .. })
        ));
    }

    #[test]
    fn helper_rejects_bare_path_name_and_relative() {
        assert!(matches!(
            require_helper_beside_or_absolute(Path::new("workerd"), "bookclerk-workerd", None),
            Err(SpawnPathError::NotAbsolute(_))
        ));
        assert!(matches!(
            require_helper_beside_or_absolute(
                Path::new("rel/bookclerk-workerd"),
                "bookclerk-workerd",
                None
            ),
            Err(SpawnPathError::NotAbsolute(_))
        ));
        // Bare names remain valid for the general spawn APIs.
        assert!(require_absolute_or_name(Path::new("workerd")).is_ok());
    }

    #[test]
    fn existing_regular_file_resolves_relative_and_rejects_missing_bare_name() {
        let dir = tempfile::tempdir().expect("tmpdir");
        let bin = dir.path().join("worker-bin");
        std::fs::write(&bin, b"x").expect("write");
        let prev = std::env::current_dir().expect("cwd");
        std::env::set_current_dir(dir.path()).expect("chdir");
        let got = require_existing_regular_file(Path::new("./worker-bin")).expect("./ ok");
        assert_eq!(got, std::fs::canonicalize(&bin).unwrap());
        let nested = dir.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        let nested_bin = nested.join("tool");
        std::fs::write(&nested_bin, b"y").unwrap();
        let got = require_existing_regular_file(Path::new("nested/tool")).expect("nested ok");
        assert_eq!(got, std::fs::canonicalize(&nested_bin).unwrap());
        let bare = require_existing_regular_file(Path::new("worker-bin")).expect("cwd bare file");
        assert_eq!(bare, std::fs::canonicalize(&bin).unwrap());
        assert!(matches!(
            require_existing_regular_file(Path::new("not-on-disk-anywhere")),
            Err(SpawnPathError::Canonicalize { .. })
        ));
        assert!(matches!(
            require_existing_regular_file(Path::new("nested")),
            Err(SpawnPathError::NotFile(_))
        ));
        std::env::set_current_dir(prev).expect("restore cwd");
    }

    #[test]
    fn create_process_path_strips_verbatim_prefix() {
        let drive = Path::new(r"\\?\C:\work\workerd.exe");
        let unc = Path::new(r"\\?\UNC\server\share\workerd.exe");
        let plain = Path::new(r"C:\work\workerd.exe");
        #[cfg(windows)]
        {
            assert_eq!(
                create_process_path(drive),
                PathBuf::from(r"C:\work\workerd.exe")
            );
            assert_eq!(
                create_process_path(unc),
                PathBuf::from(r"\\server\share\workerd.exe")
            );
            assert_eq!(create_process_path(plain), plain);
        }
        #[cfg(not(windows))]
        {
            assert_eq!(create_process_path(drive), drive);
            assert_eq!(create_process_path(unc), unc);
            assert_eq!(create_process_path(plain), plain);
        }
    }
}
