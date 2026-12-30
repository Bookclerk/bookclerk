//! Reads a theme out of an unpacked plugin package.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use crate::document::{Theme, ThemeSource, MAX_THEME_BYTES};
use crate::error::ThemeError;
use crate::png::MAX_LOGO_BYTES;

/// Why a package's theme could not be used.
#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    /// A file is missing, is a link, or can't be read.
    #[error("read {}: {source}", path.display())]
    Read {
        /// Path relative to the package.
        path: PathBuf,
        /// The system's reason.
        source: std::io::Error,
    },
    /// The document or a logo breaks a rule of the format.
    #[error("{file}: {error}")]
    Theme {
        /// The theme document's path in the package.
        file: String,
        /// The broken rule.
        error: ThemeError,
    },
}

/// A theme with the package files it was read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackagedTheme {
    /// The frozen theme.
    pub theme: Theme,
    /// Paths of the document and its logos, relative to the package, for an
    /// archive to hold.
    pub files: Vec<String>,
}

impl PackagedTheme {
    /// Reads and checks a package's theme.
    ///
    /// Every read is bounded by the format's own limit, and a link anywhere
    /// on the way to a file is refused, so nothing outside the package is
    /// read whatever the document says.
    ///
    /// # Arguments
    ///
    /// * `root` - The package's folder.
    /// * `file` - `[theme].file` of its validated `plugin.toml`; logo paths
    ///   are relative to `root` too.
    /// * `name` - The plugin's name, which becomes the theme's.
    ///
    /// # Errors
    ///
    /// A [`PackageError`] naming the file and what is wrong.
    pub fn read(root: &Path, file: &str, name: &str) -> Result<Self, PackageError> {
        let refuse = |error: ThemeError| PackageError::Theme {
            file: file.to_string(),
            error,
        };
        let document = read_bounded(root, file, MAX_THEME_BYTES)?;
        let source = ThemeSource::parse(&document).map_err(refuse)?;
        let logos = source
            .logo_paths()
            .into_iter()
            .map(|path| Ok((path.to_string(), read_bounded(root, path, MAX_LOGO_BYTES)?)))
            .collect::<Result<Vec<_>, PackageError>>()?;
        let theme = source
            .freeze(name, |path| {
                let logo = logos.iter().find(|(logo, _)| logo == path);
                logo.map(|(_, bytes)| bytes.clone())
            })
            .map_err(refuse)?;
        let files = std::iter::once(file.to_string())
            .chain(logos.into_iter().map(|(path, _)| path))
            .collect();
        Ok(Self { theme, files })
    }
}

/// Reads a regular file under `root`, at most one byte past `limit` so the
/// caller's own size check refuses a longer one.
fn read_bounded(root: &Path, relative: &str, limit: usize) -> Result<Vec<u8>, PackageError> {
    let fail = |source: std::io::Error| PackageError::Read {
        path: relative.into(),
        source,
    };
    let mut path = root.to_path_buf();
    let mut is_file = false;
    for part in relative.split('/') {
        path.push(part);
        let found = std::fs::symlink_metadata(&path).map_err(fail)?;
        if found.is_symlink() {
            return Err(fail(std::io::Error::other("is a link")));
        }
        is_file = found.is_file();
    }
    // Asked before opening: opening a named pipe would wait for a writer.
    if !is_file {
        return Err(fail(std::io::Error::other("is not a file")));
    }
    let opened = std::fs::File::open(&path).map_err(fail)?;
    let limit = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    let mut bytes = Vec::new();
    opened.take(limit).read_to_end(&mut bytes).map_err(fail)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::png::tests::png;

    #[test]
    fn a_package_is_read_within_its_folder_and_limits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("package");
        std::fs::create_dir_all(root.join("art")).unwrap();
        let document = r#"{"schemaVersion":1,"logos":{"light":"art/a.png","alt":"A"}}"#;
        std::fs::write(root.join("theme.json"), document).unwrap();
        let missing = PackagedTheme::read(&root, "theme.json", "A").unwrap_err();
        assert!(missing.to_string().starts_with("read art/a.png: "));

        std::fs::write(root.join("art/a.png"), png(40, 40, &[])).unwrap();
        let read = PackagedTheme::read(&root, "theme.json", "A").unwrap();
        assert_eq!(read.files, ["theme.json", "art/a.png"]);
        assert_eq!(read.theme.name(), "A");

        std::fs::write(root.join("big.json"), vec![b' '; MAX_THEME_BYTES * 4]).unwrap();
        let big = PackagedTheme::read(&root, "big.json", "A").unwrap_err();
        assert_eq!(
            big.to_string(),
            "big.json: the file is larger than 16384 bytes"
        );
        assert!(PackagedTheme::read(&root, "art", "A").is_err());

        #[cfg(unix)]
        {
            std::fs::write(dir.path().join("secret.png"), png(40, 40, &[])).unwrap();
            std::fs::remove_file(root.join("art/a.png")).unwrap();
            std::os::unix::fs::symlink("../../secret.png", root.join("art/a.png")).unwrap();
            let linked = PackagedTheme::read(&root, "theme.json", "A").unwrap_err();
            assert_eq!(linked.to_string(), "read art/a.png: is a link");
        }
    }
}
