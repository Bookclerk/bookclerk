//! Turning `[capabilities.host_files]` paths and path settings into real
//! folders on this host, and keeping the protected ones out of reach.
//!
//! [`HostPath`] says where a manifest path starts; [`resolve_host_path`]
//! finds that folder on this operating system. [`ProtectedPaths`] then
//! judges the resolved path with every symlink followed, so a link inside
//! an approved folder cannot reach a protected one:
//!
//! - the system folders of every operating system
//!   ([`PROTECTED_UNIX_PATHS`], [`PROTECTED_WINDOWS_PATHS`]), with the
//!   holes immutable distributions need ([`UNPROTECTED_UNIX_HOLES`]);
//! - other programs' keys under the home folder ([`PROTECTED_HOME_PATHS`]);
//! - Bookclerk's own state in the files directory: `master.key`, the
//!   database, node identity, `config.toml`, plugin installs and plugin
//!   state, the search index, the stage journal and logs;
//! - for a host file, Bookclerk's download scratch
//!   ([`ProtectedPaths::check_host_file`]).
//!
//! The user's own temporary folder is a hole too, since macOS keeps it under
//! `/private/var`.
//!
//! A read ([`ProtectedPaths::check_read`]) is refused inside a protected
//! folder. A folder handed over whole, such as the local destination's
//! output root ([`ProtectedPaths::check_tree`]), is also refused when it
//! holds a protected folder, so `/`, a drive's root, the home folder or the
//! files directory itself cannot be one. It may lie in the files directory
//! wherever that is: a server keeps its own under `/var/lib`, and its books
//! there until told otherwise.

use std::path::{Component, Path, PathBuf};

use bookclerk_config::{FolderRefusal, FolderRules};
use bookclerk_plugin_manifest::{
    protected_in, HostPath, HostPathRoot, PROTECTED_HOME_PATHS, PROTECTED_UNIX_PATHS,
    PROTECTED_WINDOWS_PATHS, UNPROTECTED_UNIX_HOLES,
};

/// Entries of the files directory no plugin may read or be handed.
const PROTECTED_FILES_DIR_ENTRIES: &[&str] = &[
    "master.key",
    "operator.token",
    "node-identity.json",
    "config.toml",
    "library.db",
    "library.db-wal",
    "library.db-shm",
    "library.db-journal",
    "plugin-grants.json",
    "plugin-databases",
    "plugins",
    "plugin-state",
    "widevine.wvd",
    "cdm",
    "search_index",
    "search_index_works",
    "library-work",
    "uploads",
    "avatars",
    "backups",
    "stage-journal",
    "logs",
];

/// Bookclerk's scratch folders: the default cache and wherever downloads are
/// unpacked. No host file is read from them; unlike the state files, they
/// may sit under a folder a plugin is handed, such as an output root that
/// holds the download folder.
///
/// # Arguments
///
/// * `config` - The loaded configuration.
#[must_use]
pub fn scratch_folders(config: &bookclerk_config::Config) -> Vec<PathBuf> {
    vec![
        config.paths().cache_dir.clone(),
        config.download_cache_dir(),
    ]
}

/// Bookclerk's state where the configuration actually keeps it: the
/// configuration file, the database with its SQLite sidecars, the search
/// index and the log folder, which `PROTECTED_FILES_DIR_ENTRIES` covers
/// only under their default names.
///
/// # Arguments
///
/// * `paths` - The configuration's resolved paths.
#[must_use]
pub fn state_files(paths: &bookclerk_config::Paths) -> Vec<PathBuf> {
    let mut files = vec![
        paths.config_file.clone(),
        paths.library_db.clone(),
        paths.search_index_dir.clone(),
        paths.log_dir.clone(),
    ];
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = paths.library_db.clone().into_os_string();
        sidecar.push(suffix);
        files.push(PathBuf::from(sidecar));
    }
    files
}

/// Why a path was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathRefusal {
    /// The path is, or is inside, a protected folder.
    #[error("{} is inside the protected folder {}", path.display(), protected.display())]
    Inside {
        /// The resolved path.
        path: PathBuf,
        /// The protected folder.
        protected: PathBuf,
    },
    /// The path is a folder that holds a protected one.
    #[error("{} holds the protected folder {}", path.display(), protected.display())]
    Holds {
        /// The resolved path.
        path: PathBuf,
        /// The protected folder inside it.
        protected: PathBuf,
    },
    /// The path is not absolute once resolved.
    #[error("{} is not an absolute path", .0.display())]
    Relative(PathBuf),
}

/// The folders no plugin may reach on this host, resolved once.
#[derive(Debug, Clone)]
pub struct ProtectedPaths {
    /// The protected folders and their exceptions, in comparison form (see
    /// [`comparable`]).
    rules: FolderRules,
    /// Bookclerk's scratch, out of reach of a host file read only (see
    /// [`scratch_folders`]).
    scratch: Vec<PathBuf>,
}

impl ProtectedPaths {
    /// The protected folders of this host.
    ///
    /// # Arguments
    ///
    /// * `files_dir` - Bookclerk's files directory.
    /// * `home` - The host user's home folder, if known.
    ///
    /// # Returns
    ///
    /// The list, with every entry resolved through symlinks where it exists.
    #[must_use]
    pub fn for_host(files_dir: &Path, home: Option<&Path>) -> Self {
        let mut system: Vec<PathBuf> = Vec::new();
        let mut always: Vec<PathBuf> = Vec::new();
        let mut holes: Vec<PathBuf> = Vec::new();
        if cfg!(windows) {
            for var in [
                "SystemRoot",
                "ProgramFiles",
                "ProgramFiles(x86)",
                "ProgramData",
            ] {
                if let Some(dir) = std::env::var_os(var) {
                    system.push(PathBuf::from(dir));
                }
            }
            for letter in 'A'..='Z' {
                for entry in PROTECTED_WINDOWS_PATHS {
                    system.push(PathBuf::from(format!("{letter}:\\{entry}")));
                }
            }
        } else {
            system.extend(PROTECTED_UNIX_PATHS.iter().map(PathBuf::from));
            holes.extend(UNPROTECTED_UNIX_HOLES.iter().map(PathBuf::from));
        }
        if let Some(home) = home {
            for entry in PROTECTED_HOME_PATHS {
                always.push(join_parts(home, entry));
            }
        }
        // The same programs' keys where the user moved those folders
        // (`XDG_CONFIG_HOME`).
        for root in [
            HostPathRoot::XdgConfig,
            HostPathRoot::XdgData,
            HostPathRoot::XdgCache,
        ] {
            let folder = HostPath {
                root,
                parts: Vec::new(),
            };
            if let Some(folder) = resolve_host_path(&folder, home) {
                always.extend(protected_in(root).map(|rest| join_parts(&folder, rest)));
            }
        }
        // A relative files directory (`--bookclerk-files ./data`) is judged
        // where it is from the working directory.
        let files_dir = std::path::absolute(files_dir).unwrap_or_else(|_| files_dir.to_path_buf());
        for entry in PROTECTED_FILES_DIR_ENTRIES {
            always.push(files_dir.join(entry));
        }
        // The user's own temporary folder stays reachable: on macOS it is
        // under `/private/var/folders`.
        holes.push(std::env::temp_dir());
        Self {
            rules: FolderRules::new(
                resolved_list(&system),
                resolved_list(&holes),
                resolved_list(&always),
                vec![real_folder(&files_dir)],
            ),
            scratch: resolved_list(&[files_dir.join("cache")]),
        }
    }

    /// The protected folders of this host for a loaded configuration:
    /// [`Self::for_host`] over its files directory, plus the configuration
    /// file and database wherever the configuration puts them (see
    /// [`state_files`]).
    ///
    /// # Arguments
    ///
    /// * `paths` - The configuration's resolved paths.
    /// * `home` - The host user's home folder, if known.
    #[must_use]
    pub fn for_config(paths: &bookclerk_config::Paths, home: Option<&Path>) -> Self {
        Self::for_host(&paths.files_dir, home).with_state_files(&state_files(paths))
    }

    /// Adds files that are protected wherever they are, such as a database
    /// the configuration keeps outside the files directory.
    ///
    /// # Arguments
    ///
    /// * `files` - The files, resolved through symlinks where they exist.
    #[must_use]
    pub fn with_state_files(mut self, files: &[PathBuf]) -> Self {
        self.rules.protect(resolved_list(&absolute_list(files)));
        self
    }

    /// Adds scratch folders no host file is read from (see
    /// [`scratch_folders`]).
    ///
    /// # Arguments
    ///
    /// * `folders` - The folders, resolved through symlinks where they exist.
    #[must_use]
    pub fn with_scratch(mut self, folders: &[PathBuf]) -> Self {
        self.scratch.extend(resolved_list(&absolute_list(folders)));
        self
    }

    /// Checks a path the host is about to read for a plugin's `HOST_FILES`:
    /// [`Self::check_read`], and out of Bookclerk's scratch as well.
    ///
    /// The answer holds only while no folder on the way changes, so the
    /// caller opens the returned path without following links.
    ///
    /// # Arguments
    ///
    /// * `path` - An absolute path.
    ///
    /// # Returns
    ///
    /// The path with every symlink followed.
    ///
    /// # Errors
    ///
    /// As [`Self::check_read`], with [`PathRefusal::Inside`] for a path in a
    /// scratch folder too.
    pub fn check_host_file(&self, path: &Path) -> Result<PathBuf, PathRefusal> {
        let real = self.check_read(path)?;
        let key = comparable(&real);
        match self.scratch.iter().find(|p| key.starts_with(p)) {
            Some(scratch) => Err(PathRefusal::Inside {
                path: real,
                protected: scratch.clone(),
            }),
            None => Ok(real),
        }
    }

    /// Checks a path the host is about to read.
    ///
    /// # Arguments
    ///
    /// * `path` - An absolute path.
    ///
    /// # Returns
    ///
    /// The path with every symlink followed (the part that does not exist
    /// yet kept as written), for the caller to read.
    ///
    /// # Errors
    ///
    /// [`PathRefusal::Inside`] when the resolved path is a protected folder
    /// or inside one, and [`PathRefusal::Relative`] for a relative path.
    pub fn check_read(&self, path: &Path) -> Result<PathBuf, PathRefusal> {
        if !path.is_absolute() {
            return Err(PathRefusal::Relative(path.to_path_buf()));
        }
        let real = resolve_existing(path);
        let refusal = self.rules.refuse_read(&comparable(&real));
        verdict(real, refusal)
    }

    /// Checks a folder the host is about to hand a plugin whole, such as an
    /// output root it may write under.
    ///
    /// # Arguments
    ///
    /// * `path` - An absolute path.
    ///
    /// # Returns
    ///
    /// The resolved path, as for [`Self::check_read`].
    ///
    /// # Errors
    ///
    /// As [`Self::check_read`], except that a folder in the files directory
    /// is not refused for the system folder that one is under, and
    /// [`PathRefusal::Holds`] when a protected folder is inside it.
    pub fn check_tree(&self, path: &Path) -> Result<PathBuf, PathRefusal> {
        if !path.is_absolute() {
            return Err(PathRefusal::Relative(path.to_path_buf()));
        }
        let real = resolve_existing(path);
        let refusal = self.rules.refuse_tree(&comparable(&real));
        verdict(real, refusal)
    }
}

/// The resolved path, or why the rules refuse it.
fn verdict(path: PathBuf, refusal: Option<FolderRefusal<'_>>) -> Result<PathBuf, PathRefusal> {
    match refusal {
        None => Ok(path),
        Some(FolderRefusal::Inside(protected)) => Err(PathRefusal::Inside {
            path,
            protected: protected.to_path_buf(),
        }),
        Some(FolderRefusal::Holds(protected)) => Err(PathRefusal::Holds {
            path,
            protected: protected.to_path_buf(),
        }),
    }
}

/// The folder a [`HostPath`] names on this host, or `None` when it names a
/// folder this operating system does not have (a Windows drive on Linux,
/// `/` on Windows, a user folder that is not set up).
///
/// # Arguments
///
/// * `path` - The parsed manifest path.
/// * `home` - The host user's home folder, if known.
///
/// # Returns
///
/// The absolute path, not yet checked against [`ProtectedPaths`].
#[must_use]
pub fn resolve_host_path(path: &HostPath, home: Option<&Path>) -> Option<PathBuf> {
    let base = match path.root {
        HostPathRoot::Home => home.map(Path::to_path_buf)?,
        HostPathRoot::UnixRoot => {
            if cfg!(windows) {
                return None;
            }
            PathBuf::from("/")
        }
        HostPathRoot::Drive(letter) => {
            if !cfg!(windows) {
                return None;
            }
            PathBuf::from(format!("{letter}:\\"))
        }
        HostPathRoot::XdgConfig => directories::BaseDirs::new()?.config_dir().to_path_buf(),
        HostPathRoot::XdgData => directories::BaseDirs::new()?.data_dir().to_path_buf(),
        HostPathRoot::XdgCache => directories::BaseDirs::new()?.cache_dir().to_path_buf(),
        HostPathRoot::XdgDocuments => directories::UserDirs::new()?.document_dir()?.to_path_buf(),
        HostPathRoot::XdgDownload => directories::UserDirs::new()?.download_dir()?.to_path_buf(),
        HostPathRoot::XdgMusic => directories::UserDirs::new()?.audio_dir()?.to_path_buf(),
    };
    Some(path.parts.iter().fold(base, |dir, part| dir.join(part)))
}

/// Every path in `paths` made absolute from the working directory.
fn absolute_list(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .map(|path| std::path::absolute(path).unwrap_or_else(|_| path.clone()))
        .collect()
}

/// Every path in `paths` in comparison form, both as written and with its
/// symlinks followed (macOS `/etc` is `/private/etc`), sorted and unique.
fn resolved_list(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = paths
        .iter()
        .flat_map(|path| [comparable(path), comparable(&resolve_existing(path))])
        .collect();
    out.sort();
    out.dedup();
    out
}

/// `path` in comparison form with its symlinks followed, and only that: what
/// an exception is made for. As written, `..` after a link would name a
/// folder other than the one it leads to.
fn real_folder(path: &Path) -> PathBuf {
    comparable(&resolve_existing(path))
}

/// `base` joined with the `/`-separated parts of `relative`.
fn join_parts(base: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(base.to_path_buf(), |dir, part| dir.join(part))
}

/// `path` with every symlink followed, one part at a time as the system
/// follows them, and the parts that do not exist kept as written.
///
/// `..` leaves the folder the parts before it lead to. After a part that does
/// not exist it only drops that part, so a link behind it is still followed.
/// Windows drops `..` before it looks at any link, and so does this there.
fn resolve_existing(path: &Path) -> PathBuf {
    let path = if cfg!(windows) {
        lexical(path)
    } else {
        path.to_path_buf()
    };
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(name) => {
                out.push(name);
                if let Ok(real) = dunce::canonicalize(&out) {
                    out = real;
                }
            }
            Component::Prefix(_) | Component::RootDir => out.push(component.as_os_str()),
        }
    }
    out
}

/// `path` with `.` dropped and `..` applied, without touching the disk.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// A path in the form protected paths are compared in: lexically
/// normalised, and lower-cased where the file system ignores case
/// (Windows and macOS by default), so `C:\WINDOWS` matches `C:\Windows`.
fn comparable(path: &Path) -> PathBuf {
    let normal = lexical(path);
    if cfg!(any(windows, target_os = "macos")) {
        PathBuf::from(normal.to_string_lossy().to_lowercase())
    } else {
        normal
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn protected(files: &Path, home: &Path) -> ProtectedPaths {
        ProtectedPaths::for_host(files, Some(home))
    }

    #[test]
    fn a_host_file_is_never_read_from_the_download_scratch() {
        let files = tempfile::tempdir().expect("files");
        let books = tempfile::tempdir().expect("books");
        let downloads = books.path().join("in-progress");
        let protected = ProtectedPaths::for_host(files.path(), None)
            .with_scratch(std::slice::from_ref(&downloads));
        for path in [files.path().join("cache/x"), downloads.join("x")] {
            assert!(
                protected.check_host_file(&path).is_err(),
                "{}",
                path.display()
            );
        }
        assert!(protected.check_host_file(&books.path().join("x")).is_ok());
        // An output root may still hold the download folder.
        assert!(protected.check_tree(books.path()).is_ok());
    }

    #[test]
    fn live_state_is_protected_where_the_configuration_keeps_it() {
        let files = tempfile::tempdir().expect("files");
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        let mut paths = bookclerk_config::Paths::from_files_dir(files.path().to_path_buf());
        paths.search_index_dir = elsewhere.path().join("index");
        let protected = ProtectedPaths::for_config(&paths, None);
        for path in [
            files.path().join("search_index_works").join("meta.json"),
            files.path().join("operator.token"),
            elsewhere.path().join("index").join("meta.json"),
        ] {
            assert!(protected.check_read(&path).is_err(), "{}", path.display());
        }
        assert!(protected
            .check_read(&files.path().join("Audiobooks"))
            .is_ok());
    }

    /// Keys other programs keep under a moved `XDG_CONFIG_HOME` count too.
    #[test]
    fn moved_user_folders_keep_their_protected_names() {
        let files = tempfile::tempdir().expect("files");
        let home = tempfile::tempdir().expect("home");
        let p = protected(files.path(), home.path());
        for (path, held) in [
            ("xdg-config/gh/hosts.yml", true),
            ("xdg-data/keyrings/login.keyring", true),
            ("xdg-config/rclone/rclone.conf", false),
        ] {
            let path = HostPath::parse(path).expect("path");
            // Where this host has those folders, not under the test's home.
            let real = resolve_host_path(&path, None).expect("user folder");
            let real = comparable(&real);
            // Every path above is a file one folder below the user folder. A
            // system folder that holds the user folder itself doesn't count.
            let base = real.ancestors().nth(2).expect("user folder");
            let found = matches!(
                p.rules.refuse_read(&real),
                Some(FolderRefusal::Inside(folder)) if !base.starts_with(folder)
            );
            assert_eq!(found, held, "{}", real.display());
        }
    }

    #[test]
    fn system_folders_keys_and_bookclerk_state_are_never_read() {
        let files = tempfile::tempdir().expect("files");
        let home = tempfile::tempdir().expect("home");
        let p = protected(files.path(), home.path());
        for path in [
            PathBuf::from("/etc/shadow"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/run/user/1000/bus"),
            home.path().join(".ssh/id_ed25519"),
            files.path().join("master.key"),
            files.path().join("plugin-state/x/data"),
        ] {
            assert!(
                matches!(p.check_read(&path), Err(PathRefusal::Inside { .. })),
                "{}",
                path.display()
            );
        }
        for path in [
            home.path().join(".aws/credentials"),
            files.path().join("Audiobooks"),
            PathBuf::from("/mnt/books"),
            PathBuf::from("/run/media/me/usb"),
            PathBuf::from("/var/home/me/.aws"),
        ] {
            assert!(p.check_read(&path).is_ok(), "{}", path.display());
        }
        assert!(matches!(
            p.check_read(Path::new("relative")),
            Err(PathRefusal::Relative(_))
        ));
    }

    #[test]
    fn a_symlink_cannot_reach_a_protected_folder() {
        let files = tempfile::tempdir().expect("files");
        let home = tempfile::tempdir().expect("home");
        std::fs::create_dir_all(home.path().join(".ssh")).expect("ssh");
        std::fs::write(home.path().join(".ssh/id"), "key").expect("key");
        std::fs::create_dir_all(home.path().join(".aws")).expect("aws");
        std::os::unix::fs::symlink(
            home.path().join(".ssh/id"),
            home.path().join(".aws/credentials"),
        )
        .expect("link");
        std::fs::write(files.path().join("master.key"), "k").expect("master");
        std::os::unix::fs::symlink(
            files.path().join("master.key"),
            home.path().join(".aws/config"),
        )
        .expect("link");
        let p = protected(files.path(), home.path());
        for linked in ["credentials", "config"] {
            assert!(
                matches!(
                    p.check_read(&home.path().join(".aws").join(linked)),
                    Err(PathRefusal::Inside { .. })
                ),
                "{linked}"
            );
        }
    }

    /// The server package keeps its library in `/var/lib/bookclerk`.
    #[test]
    fn books_may_be_kept_in_a_files_directory_under_a_system_folder() {
        let p = ProtectedPaths::for_host(Path::new("/var/lib/bookclerk"), None);
        for tree in ["/var/lib/bookclerk/Audiobooks", "/var/lib/bookclerk/a/b"] {
            // macOS reaches `/var` through a link.
            let real = resolve_existing(Path::new(tree));
            assert_eq!(p.check_tree(Path::new(tree)), Ok(real));
            // A host value is still never read from under a system folder.
            assert!(p.check_read(Path::new(tree)).is_err(), "{tree}");
        }
        for tree in [
            "/var/lib/bookclerk",
            "/var/lib/bookclerk/plugins",
            "/var/lib/bookclerk/plugin-state/x",
            "/var/lib/bookclerk/uploads",
            "/var/lib",
            "/var/lib/bookclerk-other",
            "/var/lib/docker",
        ] {
            assert!(p.check_tree(Path::new(tree)).is_err(), "{tree}");
        }
        // A system folder doesn't become Bookclerk's own by being named.
        for (files, tree) in [("/var", "/var/lib/docker"), ("/", "/etc/ssh")] {
            let p = ProtectedPaths::for_host(Path::new(files), None);
            assert!(p.check_tree(Path::new(tree)).is_err(), "{files}: {tree}");
        }
    }

    /// A link in the files directory is judged by where it leads.
    #[test]
    fn a_link_out_of_the_files_directory_is_not_bookclerks_own() {
        let files = tempfile::tempdir().expect("files");
        let link = files.path().join("Audiobooks");
        std::os::unix::fs::symlink("/etc", &link).expect("link");
        let state = files.path().join("books");
        std::fs::create_dir(files.path().join("plugins")).expect("plugins");
        std::os::unix::fs::symlink(files.path().join("plugins"), &state).expect("link");
        let p = ProtectedPaths::for_host(files.path(), None);
        // A part that does not exist must not hide the link behind it.
        let hidden = files.path().join("missing/../Audiobooks");
        assert!(p.check_read(&hidden).is_err());
        for tree in [link.join("ssh"), link, state, hidden] {
            assert!(p.check_tree(&tree).is_err(), "{}", tree.display());
        }
    }

    /// `..` after a link leads out of where the link points, not back to
    /// the folder the link is in.
    #[test]
    fn a_files_directory_is_exempt_only_where_it_really_is() {
        let dir = tempfile::tempdir().expect("dir");
        let real = dir.path().canonicalize().expect("real");
        std::fs::create_dir_all(real.join("srv/child")).expect("srv");
        std::fs::create_dir(real.join("other")).expect("other");
        std::os::unix::fs::symlink(real.join("srv/child"), real.join("other/link")).expect("link");
        let files_dir = real.join("other/link/..");
        let p = ProtectedPaths::for_host(&files_dir, None);
        assert_eq!(real_folder(&files_dir), comparable(&real.join("srv")));
        // Its own folders stay protected under both names.
        for tree in ["srv/plugins", "other/link/../plugins"] {
            assert!(p.check_tree(&real.join(tree)).is_err(), "{tree}");
        }
    }

    #[test]
    fn a_folder_handed_over_whole_may_not_hold_a_protected_one() {
        let files = tempfile::tempdir().expect("files");
        let home = tempfile::tempdir().expect("home");
        let p = protected(files.path(), home.path());
        for tree in [
            PathBuf::from("/"),
            PathBuf::from("/var"),
            home.path().to_path_buf(),
            files.path().to_path_buf(),
        ] {
            assert!(p.check_tree(&tree).is_err(), "{}", tree.display());
        }
        for tree in [
            files.path().join("Audiobooks"),
            home.path().join("Audiobooks"),
            PathBuf::from("/mnt/library"),
            PathBuf::from("/var/home/me/Audiobooks"),
        ] {
            assert!(p.check_tree(&tree).is_ok(), "{}", tree.display());
        }
    }

    #[test]
    fn manifest_paths_resolve_on_this_operating_system() {
        let home = Path::new("/home/me");
        let at =
            |text: &str| resolve_host_path(&HostPath::parse(text).expect("parses"), Some(home));
        assert_eq!(at("~/.aws"), Some(PathBuf::from("/home/me/.aws")));
        assert_eq!(at("/mnt/books/key"), Some(PathBuf::from("/mnt/books/key")));
        assert_eq!(at("D:/Books/key"), None, "a Windows drive is not here");
        assert!(at("xdg-config/rclone").is_some_and(|p| p.ends_with("rclone")));
    }
}
