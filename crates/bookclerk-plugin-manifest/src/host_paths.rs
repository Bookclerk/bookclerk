//! Where a `[capabilities.host_files]` path points, and the places no plugin
//! may read on any operating system.
//!
//! A path is written the same way on every host, like a Flatpak filesystem
//! permission:
//!
//! - `~/<path>` is under the host user's home;
//! - `xdg-config`, `xdg-data`, `xdg-cache`, `xdg-documents`, `xdg-download`
//!   and `xdg-music`, optionally followed by `/<path>`, are under that
//!   folder as the host's operating system names it (XDG on Linux, the
//!   `~/Library` folders on macOS, the known folders on Windows);
//! - `/<path>` is an absolute path on Linux or macOS, and `C:/<path>` (any
//!   drive letter) one on Windows, such as a mounted drive. A path for
//!   another operating system is simply not read.
//!
//! The parts after the root are separated by `/`, and none is empty, `.` or
//! `..`.
//!
//! The protected lists below hold the system folders that stay out of
//! reach whatever the operator approves, borrowed from Flatpak's reserved
//! paths and extended to macOS and Windows. A manifest naming one is
//! refused here; the host checks again on the resolved, symlink-free path,
//! with its own files directory and the operating system's real folders
//! added.

/// A named folder a host file path may start from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostPathRoot {
    /// `~`: the host user's home.
    Home,
    /// `xdg-config`: per-user configuration (`$XDG_CONFIG_HOME`,
    /// `~/Library/Application Support`, `%APPDATA%`).
    XdgConfig,
    /// `xdg-data`: per-user data (`$XDG_DATA_HOME`,
    /// `~/Library/Application Support`, `%APPDATA%`).
    XdgData,
    /// `xdg-cache`: per-user caches (`$XDG_CACHE_HOME`, `~/Library/Caches`,
    /// `%LOCALAPPDATA%`).
    XdgCache,
    /// `xdg-documents`: the user's documents folder.
    XdgDocuments,
    /// `xdg-download`: the user's downloads folder.
    XdgDownload,
    /// `xdg-music`: the user's music folder.
    XdgMusic,
    /// `/`: the root of the file system on Linux and macOS.
    UnixRoot,
    /// `<letter>:/`: the root of one Windows drive, letter upper-cased.
    Drive(char),
}

impl HostPathRoot {
    /// The named roots, with the word a path starts with.
    const NAMED: [(&'static str, Self); 6] = [
        ("xdg-config", Self::XdgConfig),
        ("xdg-data", Self::XdgData),
        ("xdg-cache", Self::XdgCache),
        ("xdg-documents", Self::XdgDocuments),
        ("xdg-download", Self::XdgDownload),
        ("xdg-music", Self::XdgMusic),
    ];
}

/// A parsed `[capabilities.host_files]` path: a root and the parts under it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HostPath {
    /// Where the path starts.
    pub root: HostPathRoot,
    /// The `/`-separated parts under the root; never empty for `~`, `/` and
    /// a drive, so a path never names a whole home or drive.
    pub parts: Vec<String>,
}

/// System folders on Linux and macOS no plugin may read, or hold inside a
/// folder it is given (Flatpak's reserved paths, plus macOS's own).
pub const PROTECTED_UNIX_PATHS: &[&str] = &[
    "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/usr", "/boot", "/etc", "/root",
    "/proc", "/sys", "/dev", "/run", "/var", "/app", "/efi", "/System", "/Library", "/private",
    "/cores",
];

/// Folders inside [`PROTECTED_UNIX_PATHS`] that stay readable: removable
/// media under `/run/media`, and the user data an immutable distribution
/// (Fedora Silverblue, Kinoite and their kin) keeps under `/var`, where
/// `/home`, `/mnt` and `/media` point.
pub const UNPROTECTED_UNIX_HOLES: &[&str] = &["/run/media", "/var/home", "/var/mnt", "/var/media"];

/// Folders on a Windows drive no plugin may read, relative to the drive's
/// root and compared without case.
pub const PROTECTED_WINDOWS_PATHS: &[&str] = &[
    "Windows",
    "Program Files",
    "Program Files (x86)",
    "ProgramData",
    "System Volume Information",
    "$Recycle.Bin",
    "Recovery",
];

/// Files and folders under the home folder no plugin may read: keys,
/// keyrings and saved sign-ins of other programs, and browser profiles.
///
/// `.aws` stays off the list on purpose: the S3 destination asks for it,
/// and the operator approves it by name.
pub const PROTECTED_HOME_PATHS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".pki",
    ".password-store",
    ".local/share/keyrings",
    "Library/Keychains",
    ".kube",
    ".docker/config.json",
    ".netrc",
    "_netrc",
    ".git-credentials",
    ".config/git/credentials",
    ".config/gh",
    ".config/gcloud",
    "AppData/Roaming/gcloud",
    ".azure",
    ".mozilla",
    ".config/google-chrome",
    ".config/chromium",
    ".config/BraveSoftware",
    ".config/microsoft-edge",
    "Library/Application Support/Firefox",
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Chromium",
    "Library/Application Support/BraveSoftware",
    "Library/Application Support/Microsoft Edge",
    "Library/Safari",
    "Library/Cookies",
    "AppData/Roaming/Mozilla",
    "AppData/Local/Google/Chrome",
    "AppData/Local/Chromium",
    "AppData/Local/BraveSoftware",
    "AppData/Local/Microsoft/Edge",
];

/// Longest path a [`HostPath`] may be written as, in bytes.
pub const MAX_HOST_PATH_LEN: usize = 200;

/// Longest operator target for a host file path (see
/// [`HostPath::parse_target`]), in bytes.
pub const MAX_HOST_FILE_TARGET_LEN: usize = 1024;

impl HostPath {
    /// Parses a path as a manifest writes it.
    ///
    /// # Arguments
    ///
    /// * `text` - The path, such as `~/.aws` or `xdg-config/rclone`.
    ///
    /// # Returns
    ///
    /// The path, or `None` when it is not one of the forms in the module
    /// docs, is longer than [`MAX_HOST_PATH_LEN`] bytes, or has a part that
    /// is empty, `.`, `..`, or holds a backslash, colon or control
    /// character.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX_HOST_PATH_LEN {
            return None;
        }
        let (root, rest, needs_parts) = if let Some(rest) = text.strip_prefix("~/") {
            (HostPathRoot::Home, Some(rest), true)
        } else if let Some(rest) = text.strip_prefix('/') {
            (HostPathRoot::UnixRoot, Some(rest), true)
        } else if let Some((letter, rest)) = drive_prefix(text) {
            (HostPathRoot::Drive(letter), Some(rest), true)
        } else {
            let (word, rest) = match text.split_once('/') {
                Some((word, rest)) => (word, Some(rest)),
                None => (text, None),
            };
            let root = HostPathRoot::NAMED
                .iter()
                .find(|(name, _)| *name == word)
                .map(|(_, root)| *root)?;
            (root, rest, false)
        };
        let parts: Vec<String> = match rest {
            None => Vec::new(),
            Some(rest) => {
                let parts: Vec<&str> = rest.split('/').collect();
                if !parts.iter().all(|part| valid_part(part)) {
                    return None;
                }
                parts.into_iter().map(str::to_string).collect()
            }
        };
        if needs_parts && parts.is_empty() {
            return None;
        }
        Some(Self { root, parts })
    }

    /// Parses where the operator points a requested host file instead (the
    /// consent form's "Read from" field, typed or from the system's
    /// picker): an absolute path on Linux and macOS (`/mnt/keys/aws`) or
    /// on Windows (`D:\\keys\\aws` or `D:/keys/aws`).
    ///
    /// # Arguments
    ///
    /// * `text` - The target, trimmed of surrounding whitespace.
    ///
    /// # Returns
    ///
    /// The path, rooted at `/` or a drive, or `None` when it is empty, longer
    /// than [`MAX_HOST_FILE_TARGET_LEN`] bytes, not absolute, names a whole
    /// root, or has a part that is empty, `.`, `..`, or holds a colon or
    /// control character. Backslashes count as separators.
    #[must_use]
    pub fn parse_target(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() || text.len() > MAX_HOST_FILE_TARGET_LEN {
            return None;
        }
        let text = text.replace('\\', "/");
        let (root, rest) = if let Some(rest) = text.strip_prefix('/') {
            (HostPathRoot::UnixRoot, rest)
        } else {
            let (letter, rest) = drive_prefix(&text)?;
            (HostPathRoot::Drive(letter), rest)
        };
        let parts: Vec<&str> = rest.split('/').collect();
        if !parts.iter().all(|part| valid_part(part)) {
            return None;
        }
        Some(Self {
            root,
            parts: parts.into_iter().map(str::to_string).collect(),
        })
    }

    /// Whether the path names, or sits inside, a folder on one of the
    /// protected lists, judged on the text alone (the host judges the
    /// resolved path again).
    ///
    /// # Returns
    ///
    /// `true` when no host would read it.
    #[must_use]
    pub fn is_protected(&self) -> bool {
        match self.root {
            HostPathRoot::Home => PROTECTED_HOME_PATHS
                .iter()
                .any(|protected| starts_with_parts(&self.parts, protected, false)),
            HostPathRoot::UnixRoot => {
                let inside = |list: &[&str]| {
                    list.iter().any(|protected| {
                        starts_with_parts(&self.parts, protected.trim_start_matches('/'), false)
                    })
                };
                inside(PROTECTED_UNIX_PATHS) && !inside(UNPROTECTED_UNIX_HOLES)
            }
            HostPathRoot::Drive(_) => PROTECTED_WINDOWS_PATHS
                .iter()
                .any(|protected| starts_with_parts(&self.parts, protected, true)),
            HostPathRoot::XdgConfig
            | HostPathRoot::XdgData
            | HostPathRoot::XdgCache
            | HostPathRoot::XdgDocuments
            | HostPathRoot::XdgDownload
            | HostPathRoot::XdgMusic => {
                protected_in(self.root).any(|rest| starts_with_parts(&self.parts, rest, false))
            }
        }
    }
}

/// The [`PROTECTED_HOME_PATHS`] that `root` also reaches, as paths inside it.
///
/// The user may have moved the folder elsewhere (`XDG_CONFIG_HOME`), and the
/// programs that keep keys there moved with it, so these are protected
/// wherever the folder is, not only at its usual place in the home folder.
/// The names of every operating system count, as they do for a `~/` path.
///
/// # Arguments
///
/// * `root` - The folder a path starts from.
///
/// # Returns
///
/// The `/`-separated paths, relative to `root`; none for a root that is not
/// a `xdg-config`, `xdg-data` or `xdg-cache` folder.
pub fn protected_in(root: HostPathRoot) -> impl Iterator<Item = &'static str> {
    let usual: &[&str] = match root {
        HostPathRoot::XdgConfig => &[".config", "Library/Application Support", "AppData/Roaming"],
        HostPathRoot::XdgData => &[
            ".local/share",
            "Library/Application Support",
            "AppData/Roaming",
        ],
        HostPathRoot::XdgCache => &[".cache", "Library/Caches", "AppData/Local"],
        HostPathRoot::Home
        | HostPathRoot::UnixRoot
        | HostPathRoot::Drive(_)
        | HostPathRoot::XdgDocuments
        | HostPathRoot::XdgDownload
        | HostPathRoot::XdgMusic => &[],
    };
    PROTECTED_HOME_PATHS.iter().filter_map(|protected| {
        usual
            .iter()
            .find_map(|folder| protected.strip_prefix(folder)?.strip_prefix('/'))
    })
}

/// `C:/rest` split into the upper-cased drive letter and `rest`.
fn drive_prefix(text: &str) -> Option<(char, &str)> {
    let mut chars = text.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    let rest = chars.as_str().strip_prefix(":/")?;
    Some((letter.to_ascii_uppercase(), rest))
}

/// Whether one path part is usable: not empty, `.` or `..`, and free of
/// backslashes, colons and control characters.
fn valid_part(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && !part
            .chars()
            .any(|c| c == '\\' || c == ':' || c.is_control())
}

/// Whether `parts` starts with the `/`-separated parts of `prefix`.
fn starts_with_parts(parts: &[String], prefix: &str, ignore_case: bool) -> bool {
    let wanted: Vec<&str> = prefix.split('/').collect();
    wanted.len() <= parts.len()
        && wanted.iter().zip(parts).all(|(want, have)| {
            if ignore_case {
                want.eq_ignore_ascii_case(have)
            } else {
                *want == have
            }
        })
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    fn parse(text: &str) -> HostPath {
        HostPath::parse(text).unwrap_or_else(|| panic!("{text} parses"))
    }

    #[test]
    fn targets_are_absolute_paths_on_either_system() {
        let unix = HostPath::parse_target(" /mnt/keys/aws ").expect("unix");
        assert_eq!(unix.root, HostPathRoot::UnixRoot);
        assert_eq!(unix.parts, ["mnt", "keys", "aws"]);
        let windows = HostPath::parse_target("d:\\keys\\aws").expect("windows");
        assert_eq!(windows.root, HostPathRoot::Drive('D'));
        assert_eq!(windows.parts, ["keys", "aws"]);
        for refused in [
            "", "aws", "~/x", "/", "C:/", "/a/../b", "/a//b", "/a/./b", "/a\u{7}",
        ] {
            assert!(HostPath::parse_target(refused).is_none(), "{refused:?}");
        }
        let long = format!("/{}", "a".repeat(MAX_HOST_FILE_TARGET_LEN));
        assert!(HostPath::parse_target(&long).is_none());
        assert!(HostPath::parse_target("/etc/aws")
            .expect("etc")
            .is_protected());
        assert!(!HostPath::parse_target("/run/media/usb")
            .expect("usb")
            .is_protected());
    }

    #[test]
    fn every_form_parses_into_its_root() {
        assert_eq!(parse("~/.aws").root, HostPathRoot::Home);
        assert_eq!(parse("xdg-config").root, HostPathRoot::XdgConfig);
        assert_eq!(parse("xdg-config/rclone/rclone.conf").parts.len(), 2);
        assert_eq!(parse("xdg-download").parts, Vec::<String>::new());
        assert_eq!(parse("/mnt/books/key").root, HostPathRoot::UnixRoot);
        assert_eq!(parse("d:/Books/key.txt").root, HostPathRoot::Drive('D'));
        for bad in [
            "",
            "~",
            "~/",
            "/",
            "C:/",
            "C:\\x",
            "xdg-other/x",
            "xdg-config/",
            "~/a//b",
            "~/a/./b",
            "~/../x",
            "/a/b:c",
            "relative/path",
            "~/a\u{7}",
        ] {
            assert_eq!(HostPath::parse(bad), None, "{bad:?}");
        }
        assert_eq!(
            HostPath::parse(&format!("~/{}", "a".repeat(MAX_HOST_PATH_LEN))),
            None
        );
    }

    #[test]
    fn system_folders_and_other_programs_keys_are_protected() {
        for protected in [
            "/etc/passwd",
            "/usr",
            "/var/lib/x",
            "/run/user/1000/keyring",
            "/System/Library",
            "/private/etc/hosts",
            "C:/Windows/System32",
            "c:/program files/x",
            "D:/ProgramData/x",
            "~/.ssh/id_ed25519",
            "~/.gnupg",
            "~/Library/Keychains/login.keychain-db",
            "xdg-config/gh/hosts.yml",
            "xdg-config/gcloud",
            "xdg-data/keyrings/login.keyring",
            "xdg-config/Mozilla/x",
            "xdg-cache/Google/Chrome/x",
        ] {
            assert!(parse(protected).is_protected(), "{protected}");
        }
        for open in [
            "/mnt/books/key",
            "/media/usb/creds",
            "/run/media/me/usb/creds",
            "/var/home/me/.aws",
            "/var/mnt/drive/x",
            "/Volumes/Drive/x",
            "/etcetera/x",
            "D:/Books/key",
            "~/.aws",
            "~/.sshkeys",
            "xdg-config/rclone",
            "xdg-config",
            "xdg-data/gh",
            "xdg-documents/gh",
        ] {
            assert!(!parse(open).is_protected(), "{open}");
        }
    }
}
