//! Files and folders that hold secrets or a copy of the library, readable by
//! the user Bookclerk runs as and nobody else.
//!
//! On Unix they get modes `0600` and `0700` whatever the umask is. On
//! Windows a new file inherits its folder's access list, and the user's
//! profile already keeps others out.

use std::fs::File;
use std::io;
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

/// Gives `staged`, a new file about to replace `target`, the permissions an
/// administrator set on `target`. Without a file there, or with one of
/// another user or group, `staged` stays private: the same bits would let
/// different people in.
///
/// # Arguments
///
/// * `staged` - The open file that will replace it.
/// * `target` - The path it will be renamed to.
///
/// # Errors
///
/// Returns an I/O error when the permissions can't be read or changed.
pub(crate) fn keep_mode(staged: &File, target: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let old = match std::fs::symlink_metadata(target) {
            Ok(old) => old,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        let new = staged.metadata()?;
        if old.is_file() && old.uid() == new.uid() && old.gid() == new.gid() {
            staged.set_permissions(old.permissions())?;
        }
    }
    #[cfg(not(unix))]
    let _ = (staged, target);
    Ok(())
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
    let folder_lets_in = paths
        .config_file
        .parent()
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
    use std::io::Write as _;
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
        warn_if_open_to_others(&paths);
        // A closed folder covers the file in it.
        set_mode(dir.path(), 0o700);
        assert!(found(&paths).is_empty());
    }
}
