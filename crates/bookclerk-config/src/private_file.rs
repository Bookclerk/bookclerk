//! Files and folders that hold secrets or a copy of the library, readable by
//! the user Bookclerk runs as and nobody else.
//!
//! On Unix they get modes `0600` and `0700` whatever the umask is. On
//! Windows a new file inherits its folder's access list, and the user's
//! profile already keeps others out.

use std::fs::File;
use std::io::{self, Write as _};
use std::path::Path;

/// Permission bits that let anyone but the owner in.
#[cfg(unix)]
const OTHERS: u32 = 0o077;

/// Creates `path` for writing, or empties the file there.
///
/// An existing file others could open is closed to them before its first new
/// byte. A device or a pipe is opened as it is.
///
/// # Arguments
///
/// * `path` - The file; its folder must exist.
///
/// # Errors
///
/// Returns an I/O error when the file can't be opened, or is another user's
/// and stays open to others.
pub fn create_private_file(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create(true).truncate(false);
    owner_only(&mut options);
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if metadata.is_file() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if metadata.permissions().mode() & OTHERS != 0 {
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
        }
        file.set_len(0)?;
    }
    Ok(file)
}

/// Creates `path` for writing, where nothing may exist yet: not even a
/// symbolic link is followed.
///
/// # Arguments
///
/// * `path` - The file; its folder must exist.
///
/// # Errors
///
/// Returns an I/O error when something is there already or the file can't be
/// created.
pub fn create_new_private_file(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create_new(true);
    owner_only(&mut options);
    options.open(path)
}

/// Makes files `options` creates readable by their owner only.
fn owner_only(options: &mut std::fs::OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = options;
}

/// Creates `path` and the missing folders above it, each closed to other
/// users. Folders that exist keep their permissions.
///
/// # Arguments
///
/// * `path` - The folder.
///
/// # Errors
///
/// Returns an I/O error when a folder can't be created.
pub fn create_private_dir_all(path: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Creates `path` closed to other users. Missing folders above it get the
/// permissions new folders usually have, since others may need them. A folder
/// that exists keeps its permissions.
///
/// # Arguments
///
/// * `path` - The folder.
///
/// # Errors
///
/// Returns an I/O error when a folder can't be created.
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    create_private_dir_all(path)
}

/// Replaces `target` with `bytes` in one step, through a private file beside
/// it that is on disk before it takes the name. An existing file's owner and
/// permissions are kept.
///
/// # Arguments
///
/// * `target` - The file; its folder must exist.
/// * `bytes` - Its new content.
///
/// # Errors
///
/// Returns an I/O error when the new file can't be written or renamed, or
/// when people who can read `target` could not read a file this user makes;
/// `target` is as it was then.
pub fn replace_private_file(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let staged = crate::settings::staging_toml_path(dir, target);
    let replaced = (|| {
        let mut file = create_new_private_file(&staged)?;
        keep_access(&file, target)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        crate::atomic_replace::replace_file(&staged, target)
    })();
    if replaced.is_err() {
        let _ = std::fs::remove_file(&staged);
        return replaced;
    }
    if let Ok(folder) = File::open(dir) {
        let _ = folder.sync_all();
    }
    Ok(())
}

/// Gives `staged`, a new file about to replace `target`, the owner and the
/// permissions `target` has: root changing a setting must not lock the
/// daemon's user out. Without a file there `staged` stays private.
///
/// # Arguments
///
/// * `staged` - The open file that will replace it, still empty.
/// * `target` - The path it will be renamed to.
///
/// # Errors
///
/// Returns an I/O error when the permissions can't be read or changed, and
/// when this user may not give the file to an owner or a group that `target`
/// lets in.
fn keep_access(staged: &File, target: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let old = match std::fs::symlink_metadata(target) {
            Ok(old) => old,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        if !old.is_file() {
            return Ok(());
        }
        let new = staged.metadata()?;
        let changed = |old: u32, new: u32| (old != new).then_some(old);
        let (uid, gid) = (changed(old.uid(), new.uid()), changed(old.gid(), new.gid()));
        if (uid, gid) != (None, None) {
            if let Err(err) = std::os::unix::fs::fchown(staged, uid, gid) {
                if locks_out(old.mode(), uid.is_some()) {
                    return Err(io::Error::new(
                        err.kind(),
                        format!(
                            "{} belongs to another user or group, who could not read it \
                             afterwards; change it as its owner or as root ({err})",
                            target.display()
                        ),
                    ));
                }
                // The owner is the same and the group had no access, so a
                // private file is right.
                return Ok(());
            }
        }
        use std::os::unix::fs::PermissionsExt as _;
        let mode = old.permissions().mode() & 0o777;
        staged.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = (staged, target);
    Ok(())
}

/// Whether replacing a file of permissions `old_mode` with one that could not
/// be given its owner and group takes access from someone who had it.
///
/// # Arguments
///
/// * `old_mode` - The permission bits of the file being replaced.
/// * `other_owner` - Whether its owner is another user; its group is another
///   one otherwise.
#[cfg(unix)]
fn locks_out(old_mode: u32, other_owner: bool) -> bool {
    other_owner || old_mode & OTHERS != 0
}

/// Logs a warning when other users of this machine can open the files
/// folder, or read `config.toml` through a folder that lets them in. For a
/// daemon's start.
///
/// # Arguments
///
/// * `paths` - The install's resolved paths.
pub fn warn_if_open_to_others(paths: &crate::Paths) {
    for finding in open_to_others(paths) {
        tracing::warn!(
            path = %finding.path.display(),
            mode = %format!("{:03o}", finding.mode),
            "{}",
            finding.advice
        );
    }
}

/// One path other users can open.
#[derive(Debug)]
struct OpenPath<'a> {
    /// The folder or the file.
    path: &'a Path,
    /// Its permission bits.
    mode: u32,
    /// What it exposes and the command that closes it.
    advice: &'static str,
}

/// The paths [`warn_if_open_to_others`] warns about.
#[cfg(unix)]
fn open_to_others(paths: &crate::Paths) -> Vec<OpenPath<'_>> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |path: &Path| {
        std::fs::metadata(path)
            .map(|metadata| metadata.permissions().mode() & 0o777)
            .unwrap_or(0)
    };
    let mut found = Vec::new();
    let files_mode = mode(&paths.files_dir);
    if files_mode & OTHERS != 0 {
        found.push(OpenPath {
            path: &paths.files_dir,
            mode: files_mode,
            advice: "other users of this machine can open the files folder, which holds the \
                     library database; close it with `chmod 700`",
        });
    }
    let config_mode = mode(&paths.config_file);
    // The folder the file itself is in, when `config.toml` is a link to it.
    let config_file =
        std::fs::canonicalize(&paths.config_file).unwrap_or_else(|_| paths.config_file.clone());
    let folder_lets_in = config_file
        .parent()
        .map(|folder| {
            // The parent of a bare file name: the working directory.
            if folder.as_os_str().is_empty() {
                Path::new(".")
            } else {
                folder
            }
        })
        .is_some_and(|folder| mode(folder) & 0o011 != 0);
    if config_mode & 0o044 != 0 && folder_lets_in {
        found.push(OpenPath {
            path: &paths.config_file,
            mode: config_mode,
            advice: "other users of this machine can read config.toml, which may hold \
                     passwords; close it with `chmod 600`",
        });
    }
    found
}

/// Windows permissions are access lists, which have no such bits.
#[cfg(not(unix))]
fn open_to_others(_paths: &crate::Paths) -> Vec<OpenPath<'_>> {
    Vec::new()
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    /// The permission bits of `path`.
    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// Sets the permission bits of `path`.
    fn set_mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn new_files_and_folders_are_private() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("a/b");
        create_private_dir_all(&folder).unwrap();
        create_private_dir_all(&folder).unwrap();
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(&dir.path().join("a")), 0o700);
        std::fs::create_dir(dir.path().join("usual")).unwrap();
        create_private_dir(&dir.path().join("above/files")).unwrap();
        assert_eq!(mode(&dir.path().join("above/files")), 0o700);
        assert_eq!(
            mode(&dir.path().join("above")),
            mode(&dir.path().join("usual"))
        );
        create_private_file(&folder.join("x")).unwrap();
        create_new_private_file(&folder.join("y")).unwrap();
        assert_eq!(mode(&folder.join("x")), 0o600);
        assert_eq!(mode(&folder.join("y")), 0o600);
    }

    #[test]
    fn an_existing_file_is_closed_and_emptied() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("archive");
        std::fs::write(&path, "a longer earlier content").unwrap();
        set_mode(&path, 0o644);
        let mut file = create_private_file(&path).unwrap();
        file.write_all(b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(mode(&path), 0o600);
    }

    #[test]
    fn a_replaced_file_keeps_its_owner_and_permissions() {
        use std::os::unix::fs::MetadataExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        replace_private_file(&path, b"one").unwrap();
        assert_eq!(mode(&path), 0o600);
        set_mode(&path, 0o640);
        // Only root may give a file away, as in a container or with `sudo`.
        let given = std::os::unix::fs::chown(&path, Some(12_345), Some(12_346)).is_ok();
        replace_private_file(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(mode(&path), 0o640);
        if given {
            let found = std::fs::metadata(&path).unwrap();
            assert_eq!((found.uid(), found.gid()), (12_345, 12_346));
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_file_that_could_not_be_given_back_is_not_replaced() {
        // Another owner could not even read a private file.
        assert!(locks_out(0o600, true));
        assert!(locks_out(0o644, true));
        // Another group only loses what it had.
        assert!(locks_out(0o640, false));
        assert!(!locks_out(0o600, false));
    }

    #[test]
    fn a_new_file_never_follows_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        std::os::unix::fs::symlink(&victim, dir.path().join("link")).unwrap();
        create_new_private_file(&dir.path().join("link")).unwrap_err();
        assert!(!victim.exists());
    }

    #[test]
    fn open_folders_and_configs_are_found() {
        let dir = tempfile::tempdir().unwrap();
        set_mode(dir.path(), 0o755);
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "").unwrap();
        set_mode(&config, 0o644);
        let paths = crate::Paths::from_files_dir(dir.path().to_path_buf());
        let found = |paths: &crate::Paths| {
            open_to_others(paths)
                .iter()
                .map(|finding| finding.path.to_path_buf())
                .collect::<Vec<_>>()
        };
        assert_eq!(found(&paths), [dir.path().to_path_buf(), config.clone()]);
        // A bare file name is in the working directory: this crate's folder.
        let bare = crate::Paths {
            config_file: "Cargo.toml".into(),
            ..paths.clone()
        };
        if std::fs::metadata("Cargo.toml")
            .unwrap()
            .permissions()
            .mode()
            & 0o044
            != 0
            && std::fs::metadata(".").unwrap().permissions().mode() & 0o011 != 0
        {
            assert!(found(&bare).contains(&"Cargo.toml".into()));
        }
        warn_if_open_to_others(&paths);
        // A closed folder covers the file in it.
        set_mode(dir.path(), 0o700);
        assert!(found(&paths).is_empty());
        // Unless the file is a link to one in an open folder.
        let open = tempfile::tempdir().unwrap();
        set_mode(open.path(), 0o755);
        let elsewhere = open.path().join("bookclerk.toml");
        std::fs::rename(&config, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &config).unwrap();
        assert_eq!(found(&paths), [config]);
    }
}
