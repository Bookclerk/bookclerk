//! Native Bookclerk portable backup (`.tar.gz` archive).

use std::fs::File;
use std::io::{BufWriter, Read as _, Seek as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

use bookclerk_archive::{BackupLimits, BackupNames};
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};

use crate::error::{MigrateError, Result};

/// Why an export its caller gave up on failed.
const STOPPED: &str = "the export was stopped";

/// Wraps an operator-facing message as [`MigrateError::Source`].
fn err(msg: impl Into<String>) -> MigrateError {
    MigrateError::Source(msg.into())
}

/// Current native backup format version.
pub const NATIVE_BACKUP_FORMAT_VERSION: u32 = 1;

/// Manifest stored at `manifest.json` inside the archive.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeBackupManifest {
    /// Archive format version written at export; importers warn when newer than supported.
    pub format_version: u32,
    /// RFC 3339 UTC timestamp when the archive was created.
    pub created_at: String,
    /// Bookclerk version string recorded for support / compatibility notes.
    pub bookclerk_version: String,
    /// Logical paths packaged (`config.toml`, `library.db`, optional `plugins/**/plugin.toml`).
    pub included: Vec<String>,
}

/// Where an install's library is, for [`export_native`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeLibrary {
    /// It is the files folder's `library.db`, and this closed file is a copy
    /// of it. The live file is never packaged: a daemon may be writing it,
    /// and its latest writes sit in `library.db-wal`.
    Copy(PathBuf),
    /// It has no schema yet, so nothing is packaged.
    Empty,
    /// It is on a server or in another folder. Nothing is packaged and the
    /// summary says so.
    Elsewhere,
}

/// Options for exporting a native backup.
#[derive(Debug, Clone)]
pub struct NativeExportOptions {
    /// Bookclerk or Libation files directory root for this operation.
    pub files_dir: PathBuf,
    /// Where the library is, and so what goes in as `library.db`.
    pub library: NativeLibrary,
    /// Destination archive path. Absolute, or relative to the process cwd.
    /// This is an operator choice and is not jailed under [`Self::files_dir`].
    pub dest: PathBuf,
    /// Bookclerk version string recorded in the backup manifest.
    pub bookclerk_version: String,
    /// Include `plugins/**/plugin.toml` (not plugin binaries).
    pub include_plugin_manifests: bool,
    /// Include `cache/` (large; off by default).
    pub include_cache: bool,
    /// Include `logs/` (off by default).
    pub include_logs: bool,
    /// Include `plugin-databases/` (SQLite binding files; plugin DDL is not migrated).
    pub include_plugin_databases: bool,
    /// Set from another thread to give the export up, for a caller that has
    /// a person waiting.
    pub stop: Arc<AtomicBool>,
}

/// Options for importing a native backup.
#[derive(Debug, Clone)]
pub struct NativeImportOptions {
    /// Path to the native backup's `.tar.gz` archive.
    pub archive: PathBuf,
    /// Destination Bookclerk files directory for import.
    pub dest_files_dir: PathBuf,
    /// When true, overwrite existing data instead of failing on conflict.
    pub force: bool,
    /// When true, report what would change without writing files.
    pub dry_run: bool,
}

/// Summary of a native export.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NativeExportSummary {
    /// Path to the native backup's `.tar.gz` archive.
    pub archive: String,
    /// Count of files packaged or restored.
    pub files: usize,
    /// Logical paths included in the archive.
    pub included: Vec<String>,
    /// What was left out and why.
    pub warnings: Vec<String>,
}

/// Summary of a native import.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NativeImportSummary {
    /// Count of files packaged or restored.
    pub files: usize,
    /// Native backup format version actually read from the archive.
    pub format_version: u32,
    /// Non-fatal warnings collected during the run (operator-facing).
    pub warnings: Vec<String>,
}

/// Export Bookclerk files-dir essentials into a `.tar.gz` archive that only
/// its owner can read.
///
/// Every file goes through the rules [`import_native`](crate::import_native)
/// applies, so an archive this writes is one that restores.
///
/// # Arguments
///
/// * `opts` - What to package and where to write it.
///
/// # Returns
///
/// What was packaged, and a warning for each file left out.
///
/// # Errors
///
/// Returns an error when a file can't be read or the archive can't be
/// written, when a folder to package holds a link, and when a plugin database
/// changed while it was copied, and when it was told to stop. A file that was
/// at `dest` is still there then, as it was.
pub fn export_native(opts: NativeExportOptions) -> Result<NativeExportSummary> {
    // `files_dir` contains collected entries. `dest` is the operator-selected
    // archive location (absolute, or cwd-relative) and is not joined onto it.
    let files_root = std::fs::canonicalize(&opts.files_dir).map_err(|source| {
        err(format!(
            "could not canonicalize files dir {}: {source}",
            opts.files_dir.display()
        ))
    })?;
    let dest = if opts.dest.is_absolute() {
        opts.dest.clone()
    } else {
        std::env::current_dir()
            .map_err(|source| err(format!("current directory: {source}")))?
            .join(&opts.dest)
    };
    reject_empty_or_nul(&dest)?;
    let mut summary = NativeExportSummary {
        archive: dest.display().to_string(),
        ..NativeExportSummary::default()
    };
    let entries = collect_entries(&opts, &files_root, &mut summary)?;
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|source| err(format!("create {}: {source}", parent.display())))?;
        }
    }
    if let Some(special) = open_special_file(&dest)? {
        // A pipe or a device, such as `/dev/stdout`, is written as it is.
        write_archive(&special, &opts, &files_root, entries, &mut summary)?;
        return Ok(summary);
    }
    // Half an archive is no backup, and must not cost an earlier one.
    let folder = dest.parent().unwrap_or(Path::new("."));
    let staged = tempfile::Builder::new()
        .prefix(".bookclerk-export-")
        .tempfile_in(folder)
        .map_err(|source| err(format!("create a file in {}: {source}", folder.display())))?;
    write_archive(staged.as_file(), &opts, &files_root, entries, &mut summary)?;
    let staged = staged.into_temp_path();
    // The last look: from here on the export is done, whatever `stop` says.
    if opts.stop.load(Ordering::Relaxed) {
        return Err(err(STOPPED));
    }
    bookclerk_config::replace_file(&staged, &dest)
        .map_err(|source| err(format!("write {}: {source}", dest.display())))?;
    // Renamed: nothing is left at the staging path to remove.
    let _ = staged.keep();
    Ok(summary)
}

/// Opens `dest` when it is a pipe, a device or a name for an open file, such
/// as `/dev/stdout`, and gives `None` when it is a file, or a link to one,
/// that a new archive takes the place of.
///
/// `/dev/stdout` names a plain file when the output is redirected to one.
/// The archive then has to go into that file: its name is not known here, and
/// replacing the `/dev/stdout` link would leave it empty. It is made private
/// before it is emptied, since a shell creates it for everyone to read.
///
/// `dest` is opened by the name it was given and with `O_CREAT`, never by a
/// path resolved first: only then does the kernel refuse a pipe or a link
/// that another user planted in a shared folder such as `/tmp`
/// (`fs.protected_fifos`, `fs.protected_symlinks`).
///
/// # Errors
///
/// Returns an error when it is a folder or can't be opened, and when it is a
/// redirected file that can't be made private. That file is then unchanged.
fn open_special_file(dest: &Path) -> Result<Option<File>> {
    let is_special = |found: &std::fs::Metadata| !found.is_file();
    let is_descriptor = names_open_file(dest);
    if !is_descriptor && !std::fs::metadata(dest).is_ok_and(|found| is_special(&found)) {
        return Ok(None);
    }
    let fail = |source: std::io::Error| err(format!("open {}: {source}", dest.display()));
    let mut file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dest)
        .map_err(fail)?;
    let found = file.metadata().map_err(fail)?;
    if is_special(&found) {
        return Ok(Some(file));
    }
    if !is_descriptor {
        return Ok(None);
    }
    make_private(&file, &found).map_err(|source| {
        err(format!(
            "the file {} goes to can't be made private to its owner: {source}",
            dest.display()
        ))
    })?;
    file.set_len(0).map_err(fail)?;
    // On macOS the open file shares its position with the descriptor, which
    // may have been written to before.
    file.rewind().map_err(fail)?;
    Ok(Some(file))
}

/// Takes away what other users may do with an open file. `found` is its
/// metadata.
///
/// # Errors
///
/// Returns an error when the file belongs to another user.
#[cfg(unix)]
fn make_private(file: &File, found: &std::fs::Metadata) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mode = found.permissions().mode();
    if mode & 0o077 == 0 {
        return Ok(());
    }
    file.set_permissions(std::fs::Permissions::from_mode(mode & 0o700))
}

/// Does nothing: a file has the access rules of its folder here.
#[cfg(not(unix))]
fn make_private(_file: &File, _found: &std::fs::Metadata) -> std::io::Result<()> {
    Ok(())
}

/// Whether `path` is, or links to, a name for a file some process has open:
/// `/dev/stdout`, `/dev/fd/1` or `/proc/self/fd/1`.
fn names_open_file(path: &Path) -> bool {
    /// More links in a row than the kernel follows.
    const MAX_LINKS: usize = 40;
    let mut path = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        let Some(folder) = path.parent().map(Path::to_path_buf) else {
            return false;
        };
        // `/dev/fd` is a link to a folder of `/proc` on Linux and a folder of
        // its own elsewhere.
        let resolved = std::fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
        if resolved == Path::new("/dev/fd")
            || (resolved.starts_with("/proc") && resolved.ends_with("fd"))
        {
            return true;
        }
        let Ok(target) = std::fs::read_link(&path) else {
            return false;
        };
        path = resolved.join(target);
    }
    false
}

/// Lists the files to package, by their names in the archive.
fn collect_entries(
    opts: &NativeExportOptions,
    files_root: &Path,
    summary: &mut NativeExportSummary,
) -> Result<Vec<(String, PathBuf)>> {
    let mut entries = Vec::new();
    let included = &mut summary.included;
    push_if_exists(files_root, "config.toml", &mut entries, included)?;
    match &opts.library {
        NativeLibrary::Copy(copy) => {
            entries.push(("library.db".into(), copy.clone()));
            included.push("library.db".into());
        }
        NativeLibrary::Empty => {}
        NativeLibrary::Elsewhere => summary.warnings.push(
            "the library is not in the files folder, so this archive does not hold it; \
             use `bookclerk db backup create --path`"
                .into(),
        ),
    }
    if opts.include_plugin_manifests {
        let plugins = files_root.join("plugins");
        collect_plugin_tomls(files_root, &plugins, &mut entries, included)?;
    }
    for (wanted, name) in [
        (opts.include_cache, "cache"),
        (opts.include_logs, "logs"),
        (opts.include_plugin_databases, "plugin-databases"),
    ] {
        if wanted {
            let dir = files_root.join(name);
            collect_dir(files_root, &dir, name, &mut entries, included, true)?;
        }
    }
    Ok(entries)
}

/// Writes the archive to `file`: the manifest, then each entry an import
/// would accept.
fn write_archive(
    file: &File,
    opts: &NativeExportOptions,
    files_root: &Path,
    entries: Vec<(String, PathBuf)>,
    summary: &mut NativeExportSummary,
) -> Result<()> {
    let plugin_databases = files_root.join("plugin-databases");
    let before = opts
        .include_plugin_databases
        .then(|| fingerprint(&entries, &plugin_databases))
        .transpose()?;
    let enc = GzEncoder::new(BufWriter::new(file), Compression::default());
    let mut builder = tar::Builder::new(enc);

    let manifest = NativeBackupManifest {
        format_version: NATIVE_BACKUP_FORMAT_VERSION,
        created_at: chrono::Utc::now().to_rfc3339(),
        bookclerk_version: opts.bookclerk_version.clone(),
        included: summary.included.clone(),
    };
    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|e| err(format!("manifest json: {e}")))?;
    let mut names = BackupNames::new();
    let manifest_size =
        u64::try_from(manifest_bytes.len()).map_err(|_| err("manifest.json is too large"))?;
    names
        .admit(b"manifest.json", manifest_size)
        .map_err(|refusal| err(format!("manifest.json: {refusal}")))?;
    append(
        &mut builder,
        "manifest.json",
        manifest_size,
        manifest_bytes.as_slice(),
        &opts.stop,
    )?;
    summary.files += 1;

    let limits = BackupLimits::DEFAULT;
    let max_files = usize::try_from(limits.max_entries).unwrap_or(usize::MAX);
    let mut total = manifest_size;
    for (arc_name, path) in &entries {
        let file =
            File::open(path).map_err(|source| err(format!("open {}: {source}", path.display())))?;
        let size = file.metadata()?.len();
        if let Err(refusal) = names.admit(arc_name.as_bytes(), size) {
            // A cache file or a log may have any name. What an install can't
            // do without must not go missing quietly.
            if arc_name.starts_with("cache/") || arc_name.starts_with("logs/") {
                summary
                    .warnings
                    .push(format!("left out {arc_name}: {refusal}"));
                continue;
            }
            return Err(err(format!("can't package {arc_name}: {refusal}")));
        }
        total = total.saturating_add(size);
        if total > limits.max_total_bytes || summary.files >= max_files {
            return Err(err(
                "the files are more than a native backup may hold; leave out the cache or the logs",
            ));
        }
        // A log may grow meanwhile. The header has its size already, so a
        // file cut short is an error and one that grew is cut there.
        append(&mut builder, arc_name, size, file.take(size), &opts.stop)?;
        summary.files += 1;
    }

    let enc = builder
        .into_inner()
        .map_err(|e| err(format!("tar finish: {e}")))?;
    enc.finish()
        .map_err(|e| err(format!("gzip finish: {e}")))?
        .into_inner()
        .map_err(|e| err(format!("write the archive: {e}")))?
        .sync_all()
        .or_else(|source| match source.kind() {
            // A pipe or a device has nothing to sync.
            std::io::ErrorKind::InvalidInput => Ok(()),
            _ => Err(source),
        })?;

    if let Some(before) = before {
        let mut now = Vec::new();
        collect_dir(
            files_root,
            &plugin_databases,
            "plugin-databases",
            &mut now,
            &mut Vec::new(),
            true,
        )?;
        if fingerprint(&now, &plugin_databases)? != before {
            return Err(err(
                "a plugin database changed while it was copied; stop bookclerkd and export again",
            ));
        }
    }
    Ok(())
}

/// Appends one regular file. A name past the header's 100 bytes gets a
/// long-name record.
///
/// # Errors
///
/// Returns an I/O error when `data` holds other than `size` bytes, the
/// archive can't be written, or `stop` is set.
fn append<W: std::io::Write>(
    builder: &mut tar::Builder<W>,
    name: &str,
    size: u64,
    data: impl std::io::Read,
    stop: &AtomicBool,
) -> Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Regular);
    header.set_size(size);
    header.set_mode(0o600);
    let mut data = Counted {
        data,
        read: 0,
        stop,
    };
    builder.append_data(&mut header, name, &mut data)?;
    if data.read != size {
        return Err(err(format!("{name} changed while it was copied")));
    }
    Ok(())
}

/// A reader that counts what it handed out, and fails once told to stop.
struct Counted<'a, R> {
    /// The file.
    data: R,
    /// Bytes read so far.
    read: u64,
    /// Whether to give up.
    stop: &'a AtomicBool,
}

impl<R: std::io::Read> std::io::Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) {
            // Not `Interrupted`, which a copy answers by reading again.
            return Err(std::io::Error::other(STOPPED));
        }
        let n = self.data.read(buf)?;
        self.read = self.read.saturating_add(u64::try_from(n).unwrap_or(0));
        Ok(n)
    }
}

/// Each packaged file under `dir` with its size and when it last changed, in
/// name order.
fn fingerprint(
    entries: &[(String, PathBuf)],
    dir: &Path,
) -> Result<Vec<(PathBuf, u64, Option<SystemTime>)>> {
    let mut found = Vec::new();
    for (_, path) in entries.iter().filter(|(_, path)| path.starts_with(dir)) {
        let metadata = std::fs::metadata(path)?;
        found.push((path.clone(), metadata.len(), metadata.modified().ok()));
    }
    found.sort();
    Ok(found)
}

/// Rejects empty paths and interior NULs before filesystem access.
fn reject_empty_or_nul(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty() {
        return Err(err("refusing empty path"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if path.as_os_str().as_bytes().contains(&0) {
            return Err(err(format!("refusing path with NUL: {}", path.display())));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        if path.as_os_str().encode_wide().any(|c| c == 0) {
            return Err(err(format!("refusing path with NUL: {}", path.display())));
        }
    }
    Ok(())
}

/// Requires `path` to stay under `root` after canonicalize + `starts_with`.
///
/// Missing leaves: canonicalize the nearest existing parent and rejoin. No
/// raw-path fallback.
fn require_under_walk_root(root: &Path, path: &Path) -> Result<PathBuf> {
    reject_empty_or_nul(root)?;
    reject_empty_or_nul(path)?;
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(err(format!("refusing path with '..': {}", path.display())));
    }
    let root_norm = std::fs::canonicalize(root).map_err(|source| {
        err(format!(
            "could not canonicalize walk root {}: {source}",
            root.display()
        ))
    })?;
    let path_norm = match std::fs::canonicalize(path) {
        Ok(c) => c,
        Err(err_canon) => {
            match std::fs::symlink_metadata(path) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(err(format!(
                        "refusing dangling or unresolvable symlink {}: {err_canon}",
                        path.display()
                    )));
                }
                Ok(_) => {
                    return Err(err(format!(
                        "could not canonicalize existing path {}: {err_canon}",
                        path.display()
                    )));
                }
                Err(meta_err) if meta_err.kind() != std::io::ErrorKind::NotFound => {
                    return Err(err(format!(
                        "could not stat path {}: {meta_err}",
                        path.display()
                    )));
                }
                Err(_) => {}
            }
            let mut suffix = Vec::new();
            let mut cursor = path.to_path_buf();
            loop {
                match std::fs::canonicalize(&cursor) {
                    Ok(canon) => {
                        let mut out = canon;
                        for part in suffix.iter().rev() {
                            out.push(part);
                        }
                        break out;
                    }
                    Err(canon_err) => {
                        match std::fs::symlink_metadata(&cursor) {
                            Ok(meta) if meta.file_type().is_symlink() => {
                                return Err(err(format!(
                                    "refusing dangling or unresolvable symlink {}: {canon_err}",
                                    cursor.display()
                                )));
                            }
                            Ok(_) => {
                                return Err(err(format!(
                                    "could not canonicalize path {}: {canon_err}",
                                    cursor.display()
                                )));
                            }
                            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                                return Err(err(format!(
                                    "could not stat path {}: {e}",
                                    cursor.display()
                                )));
                            }
                            Err(_) => {}
                        }
                        let name = cursor
                            .file_name()
                            .ok_or_else(|| {
                                err(format!("path has no file name: {}", path.display()))
                            })?
                            .to_os_string();
                        suffix.push(name);
                        match cursor.parent() {
                            Some(parent) if !parent.as_os_str().is_empty() => {
                                cursor = parent.to_path_buf();
                            }
                            _ => {
                                return Err(err(format!(
                                    "could not canonicalize path {} under {}: {canon_err}",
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
        return Err(err(format!(
            "path {} escapes walk root {}",
            path_norm.display(),
            root_norm.display()
        )));
    }
    Ok(path_norm)
}

/// Adds `rel` to the export list when that file exists under the files dir.
fn push_if_exists(
    root: &Path,
    rel: &str,
    entries: &mut Vec<(String, PathBuf)>,
    included: &mut Vec<String>,
) -> Result<()> {
    reject_empty_or_nul(root)?;
    let path = root.join(rel);
    require_under_walk_root(root, &path)?;
    if path.is_file() {
        entries.push((rel.to_string(), path));
        included.push(rel.to_string());
    }
    Ok(())
}

/// Walks a directory into archive entries (`cache/`, `logs/`); missing dirs are skipped.
///
/// A genuinely missing optional root is skipped before canonicalization. A
/// dangling symlink is not "missing" and is rejected by [`require_under_walk_root`].
/// Symlink directory entries (including a symlinked optional root) are refused
/// before canonicalize so a self-loop cannot re-enter and inflate the walk.
/// `walk_root` is the existing files directory, not the optional child.
fn collect_dir(
    walk_root: &Path,
    dir: &Path,
    arc_prefix: &str,
    entries: &mut Vec<(String, PathBuf)>,
    included: &mut Vec<String>,
    recursive: bool,
) -> Result<()> {
    if optional_export_dir_absent(dir)? {
        return Ok(());
    }
    let dir_meta = std::fs::symlink_metadata(dir)
        .map_err(|source| err(format!("stat export dir {}: {source}", dir.display())))?;
    if dir_meta.file_type().is_symlink() {
        return Err(err(format!(
            "refusing symlink export directory: {}",
            dir.display()
        )));
    }
    let dir_canon = require_under_walk_root(walk_root, dir)?;
    if !dir_meta.is_dir() {
        return Ok(());
    }
    included.push(format!("{arc_prefix}/"));
    for entry in std::fs::read_dir(&dir_canon)? {
        let entry = entry?;
        let entry_path = entry.path();
        let file_type = entry.file_type().map_err(|source| {
            err(format!(
                "stat export entry {}: {source}",
                entry_path.display()
            ))
        })?;
        if file_type.is_symlink() {
            return Err(err(format!(
                "refusing symlink export entry: {}",
                entry_path.display()
            )));
        }
        let path = require_under_walk_root(walk_root, &entry_path)?;
        let name = entry.file_name();
        let arc_name = format!("{arc_prefix}/{}", name.to_string_lossy());
        if file_type.is_file() {
            entries.push((arc_name, path));
        } else if recursive && file_type.is_dir() {
            // Recurse on the directory entry path (not a resolved alias).
            collect_dir(walk_root, &entry_path, &arc_name, entries, included, true)?;
        }
    }
    Ok(())
}

/// True when `path` does not exist. Symlinks, including dangling ones, are present.
fn optional_export_dir_absent(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(source) => Err(err(format!("stat {}: {source}", path.display()))),
    }
}

/// Collects `plugins/**/plugin.toml` only (binaries stay out of the portable backup).
///
/// A missing `plugins/` directory is skipped. `files_root` is the containment root.
fn collect_plugin_tomls(
    files_root: &Path,
    plugins_root: &Path,
    entries: &mut Vec<(String, PathBuf)>,
    included: &mut Vec<String>,
) -> Result<()> {
    if optional_export_dir_absent(plugins_root)? {
        return Ok(());
    }
    let plugins_meta = std::fs::symlink_metadata(plugins_root).map_err(|source| {
        err(format!(
            "stat plugins dir {}: {source}",
            plugins_root.display()
        ))
    })?;
    if plugins_meta.file_type().is_symlink() {
        return Err(err(format!(
            "refusing symlink plugins directory: {}",
            plugins_root.display()
        )));
    }
    let plugins_root = require_under_walk_root(files_root, plugins_root)?;
    if !plugins_meta.is_dir() {
        return Ok(());
    }
    included.push("plugins/**/plugin.toml".into());
    let root_toml =
        require_under_walk_root(plugins_root.as_path(), &plugins_root.join("plugin.toml"))?;
    if root_toml.is_file() {
        entries.push(("plugins/plugin.toml".into(), root_toml));
    }
    for entry in std::fs::read_dir(&plugins_root)? {
        let entry = entry?;
        let entry_path = entry.path();
        let file_type = entry.file_type().map_err(|source| {
            err(format!(
                "stat plugin entry {}: {source}",
                entry_path.display()
            ))
        })?;
        if file_type.is_symlink() {
            return Err(err(format!(
                "refusing symlink plugin entry: {}",
                entry_path.display()
            )));
        }
        if !file_type.is_dir() {
            continue;
        }
        let path = require_under_walk_root(plugins_root.as_path(), &entry_path)?;
        let toml = require_under_walk_root(plugins_root.as_path(), &path.join("plugin.toml"))?;
        if toml.is_file() {
            let name = entry.file_name();
            entries.push((
                format!("plugins/{}/plugin.toml", name.to_string_lossy()),
                toml,
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Options packaging everything in `files_dir`, with no library.
    fn everything(files_dir: &Path, dest: &Path) -> NativeExportOptions {
        NativeExportOptions {
            files_dir: files_dir.to_path_buf(),
            library: NativeLibrary::Empty,
            dest: dest.to_path_buf(),
            bookclerk_version: "0.1.0-test".into(),
            include_plugin_manifests: true,
            include_cache: true,
            include_logs: true,
            include_plugin_databases: true,
            stop: Arc::default(),
        }
    }

    /// Writes `text` at `path` and the folders above it.
    fn put(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn what_an_export_writes_an_import_restores() {
        let tmp = tempfile::tempdir().unwrap();
        let files = tmp.path().join("files");
        put(files.join("config.toml"), "library.auto_acquire = false\n");
        put(files.join("master.key"), "secret");
        put(files.join("library.db"), "live, with writes missing");
        put(files.join("library.db-wal"), "the missing writes");
        put(
            files.join("plugins/example/plugin.toml"),
            "id = \"example\"\n",
        );
        put(files.join("plugins/example/guest"), "binary");
        put(files.join("logs/bookclerkd.log"), "line");
        put(files.join("plugin-databases/p/A.db"), "rows");
        // Past the 100 bytes a tar header holds, and once a failed export.
        let long = format!("cache/{}/{}", "d".repeat(80), "f".repeat(80));
        put(files.join(&long), "cover");
        let copy = tmp.path().join("copy.db");
        put(copy.clone(), "the consistent copy");

        let archive = tmp.path().join("backup.tar.gz");
        let mut opts = everything(&files, &archive);
        opts.library = NativeLibrary::Copy(copy);
        let summary = export_native(opts).unwrap();
        assert_eq!(summary.files, 7);
        assert!(summary.warnings.is_empty(), "{:?}", summary.warnings);
        assert!(!files.join("backup.tar.gz").exists());

        let dest = tmp.path().join("restored");
        let restored = crate::import_native(NativeImportOptions {
            archive,
            dest_files_dir: dest.clone(),
            force: false,
            dry_run: false,
        })
        .unwrap();
        assert_eq!(restored.files, 7);
        assert_eq!(restored.format_version, NATIVE_BACKUP_FORMAT_VERSION);
        assert!(restored.warnings.is_empty(), "{:?}", restored.warnings);
        let text = |name: &str| std::fs::read_to_string(dest.join(name)).unwrap();
        assert_eq!(text("config.toml"), "library.auto_acquire = false\n");
        assert_eq!(text("library.db"), "the consistent copy");
        assert_eq!(text("plugin-databases/p/A.db"), "rows");
        assert_eq!(text(&long), "cover");
        assert!(dest.join("plugins/example/plugin.toml").is_file());
        assert!(!dest.join("plugins/example/guest").exists());
        assert!(!dest.join("master.key").exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_archive_is_private_even_over_an_open_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let files = tmp.path().join("files");
        put(files.join("config.toml"), "x");
        let archive = tmp.path().join("backup.tar.gz");
        let mode = || std::fs::metadata(&archive).unwrap().permissions().mode() & 0o777;
        export_native(everything(&files, &archive)).unwrap();
        assert_eq!(mode(), 0o600);
        std::fs::set_permissions(&archive, std::fs::Permissions::from_mode(0o644)).unwrap();
        export_native(everything(&files, &archive)).unwrap();
        assert_eq!(mode(), 0o600);
    }

    #[test]
    fn a_library_elsewhere_is_said_to_be_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let files = tmp.path().join("files");
        put(files.join("library.db"), "left from before the move");
        let mut opts = everything(&files, &tmp.path().join("backup.tar.gz"));
        opts.library = NativeLibrary::Elsewhere;
        let summary = export_native(opts).unwrap();
        assert!(summary.included.is_empty());
        assert_eq!(summary.warnings.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn leaves_out_a_cache_file_an_import_would_refuse() {
        let tmp = tempfile::tempdir().unwrap();
        let files = tmp.path().join("files");
        put(files.join("cache/a:b"), "x");
        put(files.join("cache/ok"), "x");
        let archive = tmp.path().join("backup.tar.gz");
        let summary = export_native(everything(&files, &archive)).unwrap();
        assert_eq!(summary.files, 2);
        assert_eq!(summary.warnings.len(), 1);
        std::fs::remove_file(&archive).unwrap();
        put(files.join("plugin-databases/p/a:b"), "x");
        assert!(export_native(everything(&files, &archive)).is_err());
        assert!(!archive.exists(), "half an archive must not stay");
    }

    #[test]
    fn a_changed_plugin_database_changes_the_fingerprint() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("plugin-databases");
        let entry = |name: &str| (name.to_owned(), dir.join(name));
        put(dir.join("a"), "one");
        let before = fingerprint(&[entry("a")], &dir).unwrap();
        assert_eq!(fingerprint(&[entry("a")], &dir).unwrap(), before);
        put(dir.join("b"), "new");
        assert_ne!(
            fingerprint(&[entry("a"), entry("b")], &dir).unwrap(),
            before
        );
        put(dir.join("a"), "three");
        assert_ne!(fingerprint(&[entry("a")], &dir).unwrap(), before);
    }

    #[test]
    fn export_skips_missing_optional_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let files = tmp.path().join("files");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join("config.toml"), b"library.auto_acquire = false\n").unwrap();
        let archive = tmp.path().join("backup.tar.gz");
        let summary = export_native(NativeExportOptions {
            files_dir: files,
            library: NativeLibrary::Empty,
            dest: archive.clone(),
            bookclerk_version: "0.1.0-test".into(),
            include_plugin_manifests: true,
            include_cache: true,
            include_logs: true,
            include_plugin_databases: true,
            stop: Arc::default(),
        })
        .expect("missing optional dirs are skipped");
        assert!(archive.is_file());
        assert!(summary.files >= 1);
        assert!(!summary.included.iter().any(|p| p.starts_with("cache")));
        assert!(!summary.included.iter().any(|p| p.starts_with("logs")));
        assert!(!summary
            .included
            .iter()
            .any(|p| p.starts_with("plugin-databases")));
        assert!(!summary.included.iter().any(|p| p.starts_with("plugins")));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_archives_place_is_replaced_and_a_device_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let files = tmp.path().join("files");
        put(files.join("config.toml"), "x = 1\n");
        let elsewhere = tmp.path().join("elsewhere");
        put(elsewhere.clone(), "kept");
        let dest = tmp.path().join("backup.tar.gz");
        std::os::unix::fs::symlink(&elsewhere, &dest).unwrap();
        export_native(everything(&files, &dest)).unwrap();
        assert_eq!(std::fs::read(&elsewhere).unwrap(), b"kept");
        assert!(std::fs::symlink_metadata(&dest).unwrap().is_file());

        let device = Path::new("/dev/null");
        export_native(everything(&files, device)).unwrap();
        assert!(!std::fs::metadata(device).unwrap().is_file());
        export_native(everything(&files, tmp.path())).unwrap_err();
    }

    #[cfg(unix)]
    #[test]
    fn an_export_to_a_redirected_stdout_writes_into_that_file() {
        use std::os::fd::AsRawFd as _;
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let files = tmp.path().join("files");
        put(files.join("config.toml"), "x = 1\n");
        let redirected = tmp.path().join("backup.tar.gz");
        let open = File::create(&redirected).unwrap();
        // As `/dev/stdout` is one: a link to the name of an open file.
        let name = tmp.path().join("stdout");
        let descriptor = format!("/dev/fd/{}", open.as_raw_fd());
        std::os::unix::fs::symlink(&descriptor, &name).unwrap();
        for dest in [Path::new(&descriptor), &name] {
            open.set_len(0).unwrap();
            // As a shell with the usual umask creates it.
            open.set_permissions(std::fs::Permissions::from_mode(0o644))
                .unwrap();
            export_native(everything(&files, dest)).unwrap();
            let mode = open.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            let written = std::fs::read(&redirected).unwrap();
            assert_eq!(written.get(..2), Some(&[0x1f, 0x8b][..]));
        }
        assert!(std::fs::symlink_metadata(&name).unwrap().is_symlink());
        assert!(!names_open_file(&redirected));
        assert!(names_open_file(Path::new("/dev/stdout")));
    }

    #[test]
    fn a_failed_or_stopped_export_leaves_an_earlier_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let files = tmp.path().join("files");
        let dest = tmp.path().join("out/backup.tar.gz");
        put(files.join("config.toml"), "x = 1\n");
        put(dest.clone(), "earlier");
        let stopped = everything(&files, &dest);
        stopped.stop.store(true, Ordering::Relaxed);
        export_native(stopped).unwrap_err();
        let mut missing = everything(&files, &dest);
        missing.library = NativeLibrary::Copy(tmp.path().join("no such file"));
        export_native(missing).unwrap_err();
        assert_eq!(std::fs::read(&dest).unwrap(), b"earlier");
        let names = || std::fs::read_dir(dest.parent().unwrap()).unwrap().count();
        assert_eq!(names(), 1);
        export_native(everything(&files, &dest)).unwrap();
        assert_ne!(std::fs::read(&dest).unwrap(), b"earlier");
        assert_eq!(names(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn export_rejects_dangling_optional_directory_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let files = tmp.path().join("files");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join("config.toml"), b"x\n").unwrap();
        std::os::unix::fs::symlink(files.join("missing-cache-target"), files.join("cache"))
            .unwrap();
        let err = export_native(NativeExportOptions {
            files_dir: files,
            library: NativeLibrary::Empty,
            dest: tmp.path().join("backup.tar.gz"),
            bookclerk_version: "0.1.0-test".into(),
            include_plugin_manifests: false,
            include_cache: true,
            include_logs: false,
            include_plugin_databases: false,
            stop: Arc::default(),
        })
        .expect_err("dangling cache symlink");
        let msg = format!("{err}");
        assert!(
            msg.contains("symlink") || msg.contains("dangling"),
            "expected dangling-symlink refusal, got {msg}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn export_rejects_cache_symlink_self_loop() {
        let tmp = tempfile::tempdir().unwrap();
        let files = tmp.path().join("files");
        let cache = files.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(files.join("config.toml"), b"x\n").unwrap();
        std::os::unix::fs::symlink(&cache, cache.join("loop")).unwrap();
        let err = export_native(NativeExportOptions {
            files_dir: files,
            library: NativeLibrary::Empty,
            dest: tmp.path().join("backup.tar.gz"),
            bookclerk_version: "0.1.0-test".into(),
            include_plugin_manifests: false,
            include_cache: true,
            include_logs: false,
            include_plugin_databases: false,
            stop: Arc::default(),
        })
        .expect_err("self-loop cache symlink");
        let msg = format!("{err}");
        assert!(
            msg.contains("symlink"),
            "expected symlink refusal, got {msg}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn export_rejects_two_directory_cache_symlink_loop() {
        let tmp = tempfile::tempdir().unwrap();
        let files = tmp.path().join("files");
        let a = files.join("cache/a");
        let b = files.join("cache/b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(files.join("config.toml"), b"x\n").unwrap();
        std::os::unix::fs::symlink(&b, a.join("to-b")).unwrap();
        std::os::unix::fs::symlink(&a, b.join("to-a")).unwrap();
        let err = export_native(NativeExportOptions {
            files_dir: files,
            library: NativeLibrary::Empty,
            dest: tmp.path().join("backup.tar.gz"),
            bookclerk_version: "0.1.0-test".into(),
            include_plugin_manifests: false,
            include_cache: true,
            include_logs: false,
            include_plugin_databases: false,
            stop: Arc::default(),
        })
        .expect_err("two-dir cache symlink loop");
        assert!(format!("{err}").contains("symlink"));
    }
}
