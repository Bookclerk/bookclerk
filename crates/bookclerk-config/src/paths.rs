//! Data-directory resolution (env, XDG, cwd fallback).

use std::env;
use std::path::PathBuf;

use directories::ProjectDirs;

/// Environment variable for the Bookclerk data directory.
pub const BOOKCLERK_FILES_DIR_ENV: &str = "BOOKCLERK_FILES_DIR";

/// Override for the config file path (`BOOKCLERK_CONFIG`).
pub const BOOKCLERK_CONFIG_ENV: &str = "BOOKCLERK_CONFIG";

/// Resolved filesystem locations for Bookclerk data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// Root data directory (accounts, DB, settings).
    pub files_dir: PathBuf,
    /// Resolved config.toml path (may be overridden by `--config` / `BOOKCLERK_CONFIG`).
    pub config_file: PathBuf,
    /// SQLite library database path.
    pub library_db: PathBuf,
    /// Temporary download / decrypt scratch space.
    pub cache_dir: PathBuf,
    /// Reserved path (legacy). Logging goes to stderr + journald; Bookclerk does
    /// not write or rotate files here.
    pub log_dir: PathBuf,
    /// The node's Tantivy works search index (`search_index_works/`).
    pub search_index_dir: PathBuf,
}

impl Paths {
    /// Build path set from an explicit files directory.
    #[must_use]
    pub fn from_files_dir(files_dir: PathBuf) -> Self {
        let config_file = files_dir.join("config.toml");
        let library_db = files_dir.join("library.db");
        let cache_dir = files_dir.join("cache");
        let log_dir = files_dir.join("logs");
        let search_index_dir = files_dir.join("search_index_works");
        Self {
            files_dir,
            config_file,
            library_db,
            cache_dir,
            log_dir,
            search_index_dir,
        }
    }

    /// Ensure directories that Bookclerk expects to exist are present.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        // Everything under it is closed to other users by this one folder.
        crate::create_private_dir_all(&self.files_dir)?;
        std::fs::create_dir_all(&self.cache_dir)?;
        std::fs::create_dir_all(&self.log_dir)?;
        std::fs::create_dir_all(&self.search_index_dir)?;
        // Install root for third-party plugins (`plugin.toml` + binary).
        std::fs::create_dir_all(self.files_dir.join("plugins"))?;
        Ok(())
    }
}

/// Resolve the Bookclerk files directory.
///
/// Precedence:
/// 1. Explicit `--bookclerk-files` / caller-provided path
/// 2. `BOOKCLERK_FILES_DIR`
/// 3. XDG data dir: `$XDG_DATA_HOME/bookclerk` (or platform equivalent)
/// 4. Fallback: `./BookclerkFiles` (cwd-relative, Docker-friendly)
///
/// The result is absolute: a relative path is taken from the folder the
/// process runs in now. A plugin guest starts in its own folder, where the
/// same relative path would name something else.
#[must_use]
pub fn resolve_files_dir(cli_override: Option<PathBuf>) -> PathBuf {
    absolute(resolve_files_dir_with(
        cli_override,
        env::var(BOOKCLERK_FILES_DIR_ENV).ok(),
    ))
}

/// `path` from the root, without asking whether it exists or following links.
///
/// # Arguments
///
/// * `path` - A path the operator gave, or a fallback.
///
/// # Returns
///
/// The absolute path, or `path` as given when the working folder cannot be
/// read; opening it then fails with the system's own error.
fn absolute(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

/// Testable core of [`resolve_files_dir`].
#[must_use]
pub fn resolve_files_dir_with(
    cli_override: Option<PathBuf>,
    env_files_dir: Option<String>,
) -> PathBuf {
    if let Some(path) = cli_override {
        return path;
    }

    if let Some(path) = env_files_dir {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    if let Some(proj) = ProjectDirs::from("app", "Bookclerk", "bookclerk") {
        return proj.data_dir().to_path_buf();
    }

    PathBuf::from("BookclerkFiles")
}

/// Resolve config file path: `BOOKCLERK_CONFIG` → `{files_dir}/config.toml`.
#[must_use]
pub fn resolve_config_path(files_dir: &std::path::Path) -> PathBuf {
    if let Ok(path) = env::var(BOOKCLERK_CONFIG_ENV) {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    files_dir.join("config.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_override_wins() {
        let path = resolve_files_dir_with(
            Some(PathBuf::from("/tmp/custom-bookclerk")),
            Some("/var/lib/bookclerk".into()),
        );
        assert_eq!(path, PathBuf::from("/tmp/custom-bookclerk"));
    }

    #[test]
    fn env_var_used_when_no_cli_override() {
        let path = resolve_files_dir_with(None, Some("/var/lib/bookclerk".into()));
        assert_eq!(path, PathBuf::from("/var/lib/bookclerk"));
    }

    #[test]
    fn blank_env_falls_through() {
        let path = resolve_files_dir_with(None, Some("   ".into()));
        // Either XDG project dir or cwd fallback — never blank.
        assert!(!path.as_os_str().is_empty());
    }

    #[test]
    fn a_relative_folder_is_taken_from_the_working_folder() {
        let cwd = env::current_dir().unwrap();
        for given in ["BookclerkFiles", "./BookclerkFiles"] {
            let path = resolve_files_dir(Some(PathBuf::from(given)));
            assert_eq!(path, cwd.join("BookclerkFiles"));
        }
        let given = cwd.join("elsewhere");
        assert_eq!(resolve_files_dir(Some(given.clone())), given);
    }

    #[test]
    fn paths_from_files_dir_layout() {
        let paths = Paths::from_files_dir(PathBuf::from("/data"));
        assert_eq!(paths.config_file, PathBuf::from("/data/config.toml"));
        assert_eq!(paths.library_db, PathBuf::from("/data/library.db"));
        assert_eq!(paths.cache_dir, PathBuf::from("/data/cache"));
        assert_eq!(
            paths.search_index_dir,
            PathBuf::from("/data/search_index_works")
        );
    }
}
