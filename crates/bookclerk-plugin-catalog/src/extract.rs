//! Expanding plugin archives, digests, and containment of host paths.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use bookclerk_archive::{extract_with, DirSink, Limits, Policy, StopReason};
use sha2::{Digest, Sha256};

use crate::error::{CatalogError, Result};
use crate::target::ArchiveFormat;

/// Hard cap on archive file size before extraction.
pub const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB
/// SHA-256 hex digest of a file.
///
/// Callers must pass a path already contained under a trusted root (for
/// example via [`safe_join`] / [`require_under`]). Trusted roots may retain
/// intentional `..` spelling until the caller canonicalizes them; this hasher
/// does not re-litigate path spelling.
///
/// # Errors
///
/// Returns an error when the file cannot be read.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// SHA-256 hex digest of bytes.
#[must_use]
pub fn sha256_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

/// Reads which format a plugin archive is in from its first bytes.
///
/// # Arguments
///
/// * `archive` - the downloaded or local archive.
///
/// # Returns
///
/// The format [`ArchiveFormat::sniff`] recognises.
///
/// # Errors
///
/// Returns an error when the file cannot be read or is neither a gzip tar
/// nor a zip archive.
fn detect_archive_format(archive: &Path) -> Result<ArchiveFormat> {
    let mut head = Vec::with_capacity(4);
    File::open(archive)?.take(4).read_to_end(&mut head)?;
    ArchiveFormat::sniff(&head).ok_or_else(|| {
        CatalogError::message(format!(
            "{} is neither a .tar.gz nor a .zip archive",
            archive.display()
        ))
    })
}

/// Expands a plugin archive into `dest`, all of it or not at all.
///
/// The walk is `bookclerk-archive`'s, the one uploads go through, under
/// [`Limits::PACKAGE`] and [`Policy::Package`]: names are held to its path
/// policy, links and devices are refused, entries are counted, and bytes are
/// counted as they are written, whatever the archive declares. A package is
/// checked against digests of its whole tree, so one refused entry refuses
/// the archive.
///
/// # Arguments
///
/// * `archive` - The archive, a gzip tar or a ZIP by its first bytes.
/// * `dest` - The folder to fill, created when missing and otherwise empty.
///   What was written before a refusal stays there for the caller to remove.
///
/// # Returns
///
/// The archive's format, read from its bytes.
///
/// # Errors
///
/// Returns an error when the archive cannot be read, is larger than
/// [`MAX_ARCHIVE_BYTES`] or neither format, passes a limit, or holds an
/// entry the walk refuses.
pub fn extract_archive(archive: &Path, dest: &Path) -> Result<ArchiveFormat> {
    for path in [archive, dest] {
        if path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(CatalogError::message(format!(
                "refusing archive or folder path with '..': {}",
                path.display()
            )));
        }
    }
    let format = detect_archive_format(archive)?;
    let file = File::open(archive)?;
    if file.metadata()?.len() > MAX_ARCHIVE_BYTES {
        return Err(CatalogError::message(format!(
            "archive exceeds {MAX_ARCHIVE_BYTES} byte limit"
        )));
    }
    fs::create_dir_all(dest)?;
    let mut sink = DirSink::new(dest);
    let report = extract_with(file, &Limits::PACKAGE, Policy::Package, &mut sink)
        .map_err(|err| CatalogError::message(err.to_string()))?;
    if let Some(reason) = report.stopped {
        return Err(CatalogError::message(match reason {
            StopReason::TooManyEntries => format!(
                "archive holds more than {} entries",
                Limits::PACKAGE.max_entries
            ),
            StopReason::TotalExceeded => "archive expands past the size limit".to_string(),
            StopReason::Corrupt => "archive is corrupt".to_string(),
        }));
    }
    if let Some(entry) = report.refused.first() {
        return Err(CatalogError::message(format!(
            "refusing archive entry `{}`: {}",
            entry.name, entry.reason
        )));
    }
    Ok(format)
}

/// Join `dest` / `rel` while rejecting absolute paths and `..` escapes.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn safe_join(dest: &Path, rel: &Path) -> Result<PathBuf> {
    if rel.is_absolute() {
        return Err(CatalogError::message(format!(
            "refusing absolute archive path: {}",
            rel.display()
        )));
    }
    let mut out = dest.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(c) => out.push(c),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(CatalogError::message(format!(
                    "refusing path traversal in archive: {}",
                    rel.display()
                )));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(CatalogError::message(format!(
                    "refusing rooted archive path: {}",
                    rel.display()
                )));
            }
        }
    }
    let canon_dest = dest.canonicalize().unwrap_or_else(|_| dest.to_path_buf());
    // Ensure out stays under dest even before create (lexical).
    if !out.starts_with(dest) && !out.starts_with(&canon_dest) {
        return Err(CatalogError::message(format!(
            "archive path escapes destination: {}",
            rel.display()
        )));
    }
    Ok(out)
}

/// Returns `path` when it stays under `root` (canonical containment).
///
/// Use before filesystem sinks that already hold an absolute path built from a
/// trusted root (install dest, staging, receipt). Prefer [`safe_join`] when the
/// relative segment is still separate.
///
/// When `path` does not exist yet, canonicalizes the nearest existing ancestor
/// and rejoins the missing suffix (same approach as bookclerk-sandbox
/// `require_under_root`) so a symlinked parent such as
/// `root/.staging -> /outside` cannot pass a lexical `starts_with` check.
///
/// # Errors
///
/// Returns when `path` contains a `ParentDir` component, or escapes `root`
/// lexically or after canonicalize.
pub fn require_under(root: &Path, path: &Path) -> Result<PathBuf> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(CatalogError::message(format!(
            "refusing path with '..': {}",
            path.display()
        )));
    }
    let root_norm = root.canonicalize().map_err(|source| {
        CatalogError::message(format!(
            "could not canonicalize root {}: {source}",
            root.display()
        ))
    })?;
    // Lexical under-root barrier *before* canonicalize/symlink_metadata sinks.
    // Compare against both the caller root and its canonical form: Windows
    // canonicalize rewrites 8.3 short names and adds a `\\?\` prefix, so a
    // same-form `starts_with(root)` still holds when the canonical form does not.
    let lexical = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root_norm.join(path)
    };
    #[cfg(not(windows))]
    if !lexical.starts_with(&root_norm) && !lexical.starts_with(root) {
        return Err(CatalogError::message(format!(
            "path {} escapes root {}",
            lexical.display(),
            root_norm.display()
        )));
    }
    let path_norm = match lexical.canonicalize() {
        Ok(c) => c,
        Err(err) => {
            match fs::symlink_metadata(&lexical) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(CatalogError::message(format!(
                        "refusing dangling or unresolvable symlink {}: {err}",
                        lexical.display()
                    )));
                }
                // Another process may have created the path between the
                // canonicalize and the stat (for example a lock file both
                // sides open with `create`); the walk below resolves it once
                // more and reports a path that still cannot be resolved.
                Ok(_) => {}
                Err(meta_err) if meta_err.kind() != std::io::ErrorKind::NotFound => {
                    return Err(CatalogError::message(format!(
                        "could not stat path {} under {}: {meta_err}",
                        lexical.display(),
                        root.display()
                    )));
                }
                Err(_) => {}
            }
            let mut suffix = Vec::new();
            let mut cursor = lexical.clone();
            // Set once a component that failed to canonicalize turned out to
            // exist: it was created concurrently, so it is resolved again.
            let mut retried = false;
            loop {
                #[cfg(not(windows))]
                if !cursor.starts_with(&root_norm) && !cursor.starts_with(root) {
                    return Err(CatalogError::message(format!(
                        "path {} escapes root {}",
                        cursor.display(),
                        root_norm.display()
                    )));
                }
                match cursor.canonicalize() {
                    Ok(canon) => {
                        let mut out = canon;
                        for part in suffix.iter().rev() {
                            out.push(part);
                        }
                        break out;
                    }
                    Err(canon_err) => {
                        match fs::symlink_metadata(&cursor) {
                            Ok(meta) if meta.file_type().is_symlink() => {
                                return Err(CatalogError::message(format!(
                                    "refusing dangling or unresolvable symlink {} under {}: {canon_err}",
                                    cursor.display(),
                                    root.display()
                                )));
                            }
                            Ok(_) if !retried => {
                                retried = true;
                                continue;
                            }
                            Ok(_) => {
                                return Err(CatalogError::message(format!(
                                    "could not canonicalize path {} under {}: {canon_err}",
                                    cursor.display(),
                                    root.display()
                                )));
                            }
                            Err(meta_err) if meta_err.kind() != std::io::ErrorKind::NotFound => {
                                return Err(CatalogError::message(format!(
                                    "could not stat path {} under {}: {meta_err}",
                                    cursor.display(),
                                    root.display()
                                )));
                            }
                            Err(_) => {}
                        }
                        let name = cursor.file_name().ok_or_else(|| {
                            CatalogError::message(format!(
                                "could not resolve path {} under {}: {err}",
                                path.display(),
                                root.display()
                            ))
                        })?;
                        suffix.push(name.to_os_string());
                        match cursor.parent() {
                            Some(parent) if !parent.as_os_str().is_empty() => {
                                cursor = parent.to_path_buf();
                            }
                            _ => {
                                return Err(CatalogError::message(format!(
                                    "could not resolve path {} under {}: {err}",
                                    path.display(),
                                    root.display()
                                )));
                            }
                        }
                    }
                }
            }
        }
    };
    if !path_norm.starts_with(&root_norm) {
        return Err(CatalogError::message(format!(
            "path {} escapes root {}",
            path_norm.display(),
            root_norm.display()
        )));
    }
    Ok(path_norm)
}

/// Lexical child path under `root` safe for `remove_dir_all` / `rename` / create.
///
/// Unlike [`require_under`], this returns the intended directory entry (not a
/// symlink target) and refuses when the leaf exists as a symlink or when a
/// resolved existing path equals the trusted root (so cleanup cannot wipe the
/// root via an in-root alias). Missing leaves are validated via [`require_under`].
///
/// # Errors
///
/// Returns when the path escapes `root`, is a symlink leaf, or would mutate the root.
pub fn require_mutable_child(root: &Path, path: &Path) -> Result<PathBuf> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(CatalogError::message(format!(
            "refusing path with '..': {}",
            path.display()
        )));
    }
    let root_norm = root.canonicalize().map_err(|source| {
        CatalogError::message(format!(
            "could not canonicalize root {}: {source}",
            root.display()
        ))
    })?;
    let lexical = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root_norm.join(path)
    };
    #[cfg(not(windows))]
    if !lexical.starts_with(&root_norm) && !lexical.starts_with(root) {
        return Err(CatalogError::message(format!(
            "path {} escapes root {}",
            lexical.display(),
            root_norm.display()
        )));
    }
    match fs::symlink_metadata(&lexical) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(CatalogError::message(format!(
                "refusing symlink for mutation: {}",
                lexical.display()
            )));
        }
        Ok(_) => {
            let canon = lexical.canonicalize().map_err(|source| {
                CatalogError::message(format!(
                    "could not canonicalize {}: {source}",
                    lexical.display()
                ))
            })?;
            if !canon.starts_with(&root_norm) || canon == root_norm {
                return Err(CatalogError::message(format!(
                    "refusing mutation of {} (not a strict child of {})",
                    lexical.display(),
                    root_norm.display()
                )));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            // Missing leaf: prove the intended spelling stays under root.
            let _ = require_under(root, &lexical)?;
        }
        Err(source) => {
            return Err(CatalogError::message(format!(
                "could not stat {}: {source}",
                lexical.display()
            )));
        }
    }
    Ok(lexical)
}

/// Write bytes to a path, creating parents.
///
/// Callers must pass a path already contained under a trusted root.
pub fn write_file(path: &Path, data: &[u8]) -> Result<()> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(CatalogError::message(format!(
            "refusing path with '..': {}",
            path.display()
        )));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut f = File::create(path)?;
    f.write_all(data)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_archive::fixtures::{
        gzip, tar_of, tar_with_lying_size, zip_of, TarEntry, ZipEntry,
    };

    #[test]
    fn rejects_zip_slip() {
        assert!(safe_join(Path::new("/tmp/out"), Path::new("../evil")).is_err());
        assert!(safe_join(Path::new("/tmp/out"), Path::new("/etc/passwd")).is_err());
        assert!(safe_join(Path::new("/tmp/out"), Path::new("ok/file")).is_ok());
    }

    #[test]
    fn the_format_is_read_from_the_bytes_and_anything_else_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let named_zip = dir.path().join("plugin.zip");
        std::fs::write(&named_zip, [0x1f, 0x8b, 8, 0, 0]).unwrap();
        assert_eq!(
            detect_archive_format(&named_zip).unwrap(),
            ArchiveFormat::TarGz,
            "a gzip stream is a tar.gz whatever its name"
        );
        let named_tgz = dir.path().join("plugin.tar.gz");
        std::fs::write(&named_tgz, b"PK\x03\x04rest").unwrap();
        assert_eq!(
            detect_archive_format(&named_tgz).unwrap(),
            ArchiveFormat::Zip
        );
        let text = dir.path().join("plugin.txt");
        std::fs::write(&text, b"plugin").unwrap();
        let err = detect_archive_format(&text).unwrap_err().to_string();
        assert!(err.contains("neither a .tar.gz nor a .zip"), "{err}");
        assert!(detect_archive_format(&dir.path().join("missing")).is_err());
    }

    /// Writes `bytes` as an archive and expands it into a new folder.
    fn expand(bytes: &[u8]) -> (tempfile::TempDir, Result<ArchiveFormat>) {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("package");
        fs::write(&archive, bytes).unwrap();
        let result = extract_archive(&archive, &dir.path().join("out"));
        (dir, result)
    }

    #[test]
    fn a_package_keeps_its_empty_folders_modes_and_archives() {
        let inner = zip_of(&[ZipEntry::Stored("x", b"x")]);
        let mut tar = tar::Builder::new(Vec::new());
        for (name, data, mode) in [
            ("./plugin.toml", &b"id"[..], 0o644),
            ("./bin/guest", b"run", 0o755),
            ("./assets/wheel.zip", &inner, 0o644),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(mode);
            tar.append_data(&mut header, name, data).unwrap();
        }
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Directory);
        header.set_size(0);
        header.set_mode(0o755);
        tar.append_data(&mut header, "./data/empty/", &b""[..])
            .unwrap();
        let (dir, result) = expand(&gzip(&tar.into_inner().unwrap()));
        assert_eq!(result.unwrap(), ArchiveFormat::TarGz);
        let out = dir.path().join("out");
        assert!(out.join("data/empty").is_dir());
        assert_eq!(fs::read(out.join("assets/wheel.zip")).unwrap(), inner);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let executable =
                |name: &str| fs::metadata(out.join(name)).unwrap().permissions().mode() & 0o111;
            assert_ne!(executable("bin/guest"), 0);
            assert_eq!(executable("plugin.toml"), 0);
        }
    }

    #[test]
    fn one_refused_entry_refuses_the_package() {
        for name in ["../up", "/abs", "a:stream", "CON.txt", "PLUGIN.toml"] {
            let (_dir, result) = expand(&zip_of(&[
                ZipEntry::Stored("plugin.toml", b"id"),
                ZipEntry::Stored(name, b"x"),
            ]));
            let err = result.unwrap_err().to_string();
            assert!(err.contains("refusing archive entry"), "{name}: {err}");
        }
        let (_dir, result) = expand(&zip_of(&[ZipEntry::Symlink("link", "/etc/passwd")]));
        assert!(result.is_err());
        let (_dir, result) = expand(&gzip(&tar_of(&[TarEntry::HardLink("h", "/etc/passwd")])));
        assert!(result.is_err());
    }

    #[test]
    fn a_package_of_too_many_entries_is_refused() {
        let names: Vec<String> = (0..=Limits::PACKAGE.max_entries)
            .map(|i| format!("d{i}/"))
            .collect();
        let folders: Vec<ZipEntry<'_>> = names.iter().map(|name| ZipEntry::Dir(name)).collect();
        let (dir, result) = expand(&zip_of(&folders));
        let err = result.unwrap_err().to_string();
        assert!(err.contains("more than 50000 entries"), "{err}");
        assert_eq!(fs::read_dir(dir.path().join("out")).unwrap().count(), 0);
    }

    #[test]
    fn a_tar_that_declares_less_than_it_holds_is_counted_by_what_it_writes() {
        let (_dir, result) = expand(&gzip(&tar_with_lying_size(
            "bomb.bin",
            &vec![0u8; 64 * 1024 * 1024],
        )));
        let err = result.unwrap_err().to_string();
        assert!(err.contains("expands past the size limit"), "{err}");
    }

    #[test]
    fn safe_join_rejects_dotdot_components() {
        // The `tar` crate refuses to *write* `..` entries; we still guard on read
        // via `safe_join` for hand-crafted or foreign archives.
        let err = safe_join(Path::new("/tmp/out"), Path::new("a/../../evil")).unwrap_err();
        assert!(
            err.to_string().contains("traversal") || err.to_string().contains("refusing"),
            "{err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn require_under_rejects_symlinked_parent_escape() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let staging = root.path().join(".staging");
        std::os::unix::fs::symlink(outside.path(), &staging).unwrap();
        let escaped = staging.join("new");
        let err = require_under(root.path(), &escaped).unwrap_err();
        assert!(
            err.to_string().contains("escapes") || err.to_string().contains("could not"),
            "{err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn require_under_rejects_dangling_symlink_leaf() {
        let root = tempfile::tempdir().unwrap();
        let outside = root.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let missing = outside.join("new.txt");
        let link = root.path().join("new.txt");
        std::os::unix::fs::symlink(&missing, &link).unwrap();
        let err = require_under(root.path(), &link).unwrap_err();
        assert!(
            err.to_string().contains("symlink"),
            "expected dangling symlink refusal, got {err}"
        );
        assert!(!missing.exists(), "must not create the outside target");
    }
}
