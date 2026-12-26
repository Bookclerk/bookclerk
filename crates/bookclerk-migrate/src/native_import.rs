//! Restoring a native backup into a files folder.
//!
//! The archive is read twice. The first pass checks every entry
//! ([`read_backup`]) and decides what will be written, the second writes each
//! file beside its target. Only when all of them are down are they renamed
//! into place, so a refused, damaged or half-read archive changes nothing. When
//! a rename fails, those before it are undone.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use bookclerk_archive::{read_backup, BackupFile, BackupKind, BackupLimits};

use crate::error::{MigrateError, Result};
use crate::native::{
    NativeBackupManifest, NativeImportOptions, NativeImportSummary, NATIVE_BACKUP_FORMAT_VERSION,
};

/// The files SQLite keeps beside a database, by suffix.
const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];

/// Restore a native backup archive into `dest_files_dir`.
///
/// The archive may hold only what [`export_native`](crate::export_native)
/// writes: `manifest.json`, `config.toml`, `library.db`, `plugin.toml` files,
/// and files under `cache/`, `logs/` and `plugin-databases/`. Anything else,
/// such as a `master.key` or a link, refuses the archive before a file is
/// written. Restored files are readable by their owner only.
///
/// # Arguments
///
/// * `opts` - The archive, the files folder and whether to overwrite.
///
/// # Returns
///
/// What was restored, and a warning for each file left as it was.
///
/// # Errors
///
/// Returns [`MigrateError::Backup`] when the archive is damaged, too large or
/// holds something a backup may not, and an I/O error when a file can't be
/// read or written.
pub fn import_native(opts: NativeImportOptions) -> Result<NativeImportSummary> {
    let mut archive = File::open(&opts.archive).map_err(|source| {
        MigrateError::Source(format!("open {}: {source}", opts.archive.display()))
    })?;
    let limits = BackupLimits::DEFAULT;

    let mut files = BTreeMap::new();
    let mut manifest = None;
    read_backup(BufReader::new(&archive), &limits, |file, data| {
        if file.kind == BackupKind::Manifest {
            let mut bytes = Vec::new();
            data.read_to_end(&mut bytes)?;
            manifest = Some(bytes);
        } else {
            files.insert(file.path.as_str().to_owned(), file.clone());
        }
        Ok(())
    })?;

    let mut summary = NativeImportSummary::default();
    read_manifest(manifest.as_deref(), &mut summary);
    let plan = Plan::new(&opts, &files, &mut summary)?;
    summary.files += plan.files.len();
    if opts.dry_run {
        return Ok(summary);
    }

    bookclerk_config::create_private_dir_all(&opts.dest_files_dir)?;
    let mut staged = Staged::new();
    archive.seek(SeekFrom::Start(0))?;
    read_backup(BufReader::new(&archive), &limits, |file, data| {
        // The same bytes gave this file in the first pass, unless the archive
        // was changed since; then it isn't in the plan and isn't written.
        match plan.files.get(file.path.as_str()) {
            Some((target, planned)) if planned == file => staged.write(target, data),
            _ => Ok(()),
        }
    })?;
    if staged.files.len() != plan.files.len() {
        return Err(MigrateError::Source(
            "the archive changed while it was read".into(),
        ));
    }
    staged.publish(&plan.stale_sidecars)?;
    Ok(summary)
}

/// Notes the manifest's format version, or why it can't be read.
fn read_manifest(bytes: Option<&[u8]>, summary: &mut NativeImportSummary) {
    let Some(bytes) = bytes else {
        summary
            .warnings
            .push("manifest.json missing from archive".into());
        return;
    };
    summary.files += 1;
    match serde_json::from_slice::<NativeBackupManifest>(bytes) {
        Ok(manifest) => {
            summary.format_version = manifest.format_version;
            if manifest.format_version > NATIVE_BACKUP_FORMAT_VERSION {
                summary.warnings.push(format!(
                    "backup format_version {} newer than supported {NATIVE_BACKUP_FORMAT_VERSION}",
                    manifest.format_version
                ));
            }
        }
        Err(err) => summary
            .warnings
            .push(format!("invalid manifest.json: {err}")),
    }
}

/// What an import will do to the files folder.
struct Plan {
    /// Files to write, by name in the archive: the target and the entry.
    files: BTreeMap<String, (PathBuf, BackupFile)>,
    /// Sidecars of databases about to be replaced. SQLite would play an old
    /// `-wal` into the new file.
    stale_sidecars: BTreeSet<PathBuf>,
}

impl Plan {
    /// Decides what to write, warning about each file left alone.
    ///
    /// # Errors
    ///
    /// Returns an error when a folder is where a file goes, or a target can't
    /// be examined.
    fn new(
        opts: &NativeImportOptions,
        files: &BTreeMap<String, BackupFile>,
        summary: &mut NativeImportSummary,
    ) -> Result<Self> {
        let mut plan = Self {
            files: BTreeMap::new(),
            stale_sidecars: BTreeSet::new(),
        };
        // A database sorts before its sidecars, so whether it is written is
        // known when they come up.
        for (name, file) in files {
            let target = file
                .path
                .components()
                .fold(opts.dest_files_dir.clone(), |dir, part| dir.join(part));
            if let Some(database) = sidecar_of(file) {
                if plan.files.contains_key(database) {
                    plan.stale_sidecars.remove(&target);
                    plan.files.insert(name.clone(), (target, file.clone()));
                } else {
                    summary
                        .warnings
                        .push(format!("skip {name}: `{database}` is not restored"));
                }
                continue;
            }
            match std::fs::symlink_metadata(&target) {
                Ok(found) if found.is_dir() => {
                    return Err(MigrateError::Source(format!(
                        "{} is a folder where the backup has a file",
                        target.display()
                    )));
                }
                Ok(_) if !opts.force => {
                    summary.warnings.push(format!(
                        "skip existing {} (pass --force to overwrite)",
                        target.display()
                    ));
                    continue;
                }
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
            if matches!(file.kind, BackupKind::Library | BackupKind::PluginDatabase) {
                plan.stale_sidecars
                    .extend(SIDECARS.map(|suffix| with_suffix(&target, suffix)));
            }
            plan.files.insert(name.clone(), (target, file.clone()));
        }
        Ok(plan)
    }
}

/// The name of the database `file` is a SQLite sidecar of, when it is one.
fn sidecar_of(file: &BackupFile) -> Option<&str> {
    if file.kind != BackupKind::PluginDatabase {
        return None;
    }
    SIDECARS
        .iter()
        .find_map(|suffix| file.path.as_str().strip_suffix(suffix))
}

/// `path` with `suffix` added to its last component.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Files written beside their targets, waiting to be renamed onto them.
/// Dropping it removes those that never were.
struct Staged {
    /// Each staged file with the target it will replace.
    files: Vec<(tempfile::TempPath, PathBuf)>,
}

impl Staged {
    /// Nothing staged.
    fn new() -> Self {
        Self { files: Vec::new() }
    }

    /// Writes `data` to a new private file beside `target`, creating missing
    /// folders.
    fn write(&mut self, target: &Path, data: &mut dyn Read) -> std::io::Result<()> {
        let folder = target.parent().unwrap_or(Path::new("."));
        bookclerk_config::create_private_dir_all(folder)?;
        // `tempfile` creates it anew, mode 0600, and never through a link.
        let file = tempfile::Builder::new()
            .prefix(".bookclerk-import-")
            .tempfile_in(folder)?;
        let mut out = BufWriter::new(file.as_file());
        std::io::copy(data, &mut out)?;
        out.flush()?;
        drop(out);
        file.as_file().sync_all()?;
        self.files
            .push((file.into_temp_path(), target.to_path_buf()));
        Ok(())
    }

    /// Moves `stale` out of the way and renames every staged file onto its
    /// target. A link there is replaced, not followed.
    ///
    /// # Errors
    ///
    /// Returns the I/O error of the first step that failed, with every file
    /// back as it was.
    fn publish(self, stale: &BTreeSet<PathBuf>) -> std::io::Result<()> {
        let mut replaced = Replaced::default();
        let done = (|| {
            for path in stale {
                replaced.set_aside(path)?;
            }
            for (staged, target) in self.files {
                replaced.replace(staged, target)?;
            }
            Ok(())
        })();
        if done.is_err() {
            replaced.undo();
        }
        done
    }
}

/// Every target changed so far and what was there. Dropping it removes the
/// old files.
#[derive(Default)]
struct Replaced {
    /// In the order they changed, each with a folder that holds the old file
    /// under its own name; `None` where nothing was.
    steps: Vec<(PathBuf, Option<tempfile::TempDir>)>,
}

impl Replaced {
    /// Makes a folder beside `path`, on the same file system, for the
    /// file there. `None` when there is none.
    fn folder_for(path: &Path) -> std::io::Result<Option<(tempfile::TempDir, PathBuf)>> {
        match std::fs::symlink_metadata(path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
            Ok(found) if found.is_dir() => {
                return Err(std::io::Error::other(format!(
                    "{} is a folder where the backup has a file",
                    path.display()
                )));
            }
            Ok(_) => {}
        }
        let name = path.file_name().unwrap_or_default();
        let folder = tempfile::Builder::new()
            .prefix(".bookclerk-replaced-")
            .tempdir_in(path.parent().unwrap_or(Path::new(".")))?;
        let old = folder.path().join(name);
        Ok(Some((folder, old)))
    }

    /// Moves the file at `path` away, if there is one.
    fn set_aside(&mut self, path: &Path) -> std::io::Result<()> {
        if let Some((folder, old)) = Self::folder_for(path)? {
            std::fs::rename(path, old)?;
            self.steps.push((path.to_path_buf(), Some(folder)));
        }
        Ok(())
    }

    /// Renames `staged` onto `target`, keeping what was there.
    fn replace(&mut self, staged: tempfile::TempPath, target: PathBuf) -> std::io::Result<()> {
        let kept = Self::folder_for(&target)?;
        if let Some((_, old)) = &kept {
            // A second name for the old file leaves no moment without one,
            // in which a daemon that starts would make a new library.
            if std::fs::hard_link(&target, old).is_err() {
                std::fs::rename(&target, old)?;
            }
        }
        let renamed = bookclerk_config::replace_file(&staged, &target);
        let moved_away = std::fs::symlink_metadata(&target).is_err();
        if renamed.is_ok() || moved_away {
            self.steps.push((target, kept.map(|(folder, _)| folder)));
        }
        renamed?;
        // Renamed: nothing is left at the staging path to remove.
        let _ = staged.keep();
        Ok(())
    }

    /// Puts every old file back, the last change first. One that can't be is
    /// left in its folder, which the log names.
    fn undo(&mut self) {
        while let Some((path, kept)) = self.steps.pop() {
            let Some(folder) = kept else {
                let _ = std::fs::remove_file(&path);
                continue;
            };
            let old = folder.path().join(path.file_name().unwrap_or_default());
            if let Err(err) = bookclerk_config::replace_file(&old, &path) {
                tracing::error!(
                    error = %err,
                    kept = %folder.keep().display(),
                    path = %path.display(),
                    "could not put a file back after a failed import"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_archive::fixtures::{gzip, tar_of, TarEntry};

    /// A folder holding `backup.tar.gz` with `entries`, and a files folder
    /// beside it.
    struct Case {
        /// Holds both.
        dir: tempfile::TempDir,
    }

    impl Case {
        /// Writes the archive.
        fn new(entries: &[TarEntry<'_>]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("backup.tar.gz"), gzip(&tar_of(entries))).unwrap();
            std::fs::create_dir(dir.path().join("files")).unwrap();
            Self { dir }
        }

        /// A path in the files folder.
        fn at(&self, name: &str) -> PathBuf {
            self.dir.path().join("files").join(name)
        }

        /// Writes a file there first, with its folder.
        fn has(self, name: &str, text: &str) -> Self {
            let path = self.at(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
            self
        }

        /// The text of a file there.
        fn text(&self, name: &str) -> String {
            std::fs::read_to_string(self.at(name)).unwrap()
        }

        /// Imports the archive.
        fn import(&self, force: bool) -> Result<NativeImportSummary> {
            import_native(NativeImportOptions {
                archive: self.dir.path().join("backup.tar.gz"),
                dest_files_dir: self.at(""),
                force,
                dry_run: false,
            })
        }

        /// Every file under the files folder.
        fn files(&self) -> Vec<String> {
            fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
                for entry in std::fs::read_dir(dir).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        walk(root, &path, out);
                    } else {
                        let name = path.strip_prefix(root).unwrap();
                        out.push(name.to_string_lossy().replace('\\', "/"));
                    }
                }
            }
            let mut out = Vec::new();
            walk(&self.at(""), &self.at(""), &mut out);
            out.sort();
            out
        }
    }

    #[test]
    fn a_name_an_export_never_writes_refuses_the_whole_archive() {
        for bad in [
            TarEntry::File("master.key", b"evil"),
            TarEntry::File("node-identity.json", b"evil"),
            TarEntry::File("plugins/echo/guest", b"evil"),
            TarEntry::File("../outside", b"evil"),
            TarEntry::Symlink("cache/link", "/etc/passwd"),
        ] {
            // The good entry comes first and must not be written either.
            let case = Case::new(&[TarEntry::File("config.toml", b"new"), bad])
                .has("master.key", "good")
                .has("config.toml", "old");
            assert!(
                matches!(case.import(true), Err(MigrateError::Backup(_))),
                "{bad:?}"
            );
            assert_eq!(case.files(), ["config.toml", "master.key"], "{bad:?}");
            assert_eq!(case.text("master.key"), "good");
            assert_eq!(case.text("config.toml"), "old");
            assert!(!case.dir.path().join("outside").exists());
        }
    }

    #[test]
    fn existing_files_stay_without_force() {
        let entries = [
            TarEntry::File("config.toml", b"new"),
            TarEntry::File("logs/a.log", b"log"),
        ];
        let case = Case::new(&entries).has("config.toml", "old");
        let summary = case.import(false).unwrap();
        assert_eq!(summary.files, 1);
        assert!(summary
            .warnings
            .iter()
            .any(|warning| warning.starts_with("skip existing")));
        assert_eq!(case.text("config.toml"), "old");
        assert_eq!(case.text("logs/a.log"), "log");
        assert_eq!(case.import(true).unwrap().files, 2);
        assert_eq!(case.text("config.toml"), "new");
        assert_eq!(case.files(), ["config.toml", "logs/a.log"]);
    }

    #[test]
    fn a_replaced_database_loses_its_old_write_ahead_log() {
        let entries = [
            TarEntry::File("library.db", b"new"),
            TarEntry::File("plugin-databases/p/A.db", b"new"),
            TarEntry::File("plugin-databases/p/A.db-wal", b"new wal"),
        ];
        let case = Case::new(&entries)
            .has("library.db", "old")
            .has("library.db-wal", "old wal")
            .has("library.db-journal", "old journal")
            .has("plugin-databases/p/A.db-shm", "old shm")
            .has("plugin-databases/p/B.db-wal", "other");
        case.import(true).unwrap();
        assert_eq!(
            case.files(),
            [
                "library.db",
                "plugin-databases/p/A.db",
                "plugin-databases/p/A.db-wal",
                "plugin-databases/p/B.db-wal",
            ]
        );
        assert_eq!(case.text("plugin-databases/p/A.db-wal"), "new wal");
    }

    #[test]
    fn a_failed_rename_undoes_the_ones_before_it() {
        let case = Case::new(&[])
            .has("config.toml", "old")
            .has("library.db", "old")
            .has("library.db-wal", "old wal")
            .has("logs/x", "kept");
        let mut staged = Staged::new();
        // The last one can't be renamed: its target became a folder.
        for name in ["config.toml", "library.db", "new", "logs"] {
            staged
                .write(&case.at(name), &mut b"new".as_slice())
                .unwrap();
        }
        let stale = BTreeSet::from(["library.db-wal", "library.db-shm"].map(|name| case.at(name)));
        staged.publish(&stale).unwrap_err();
        assert_eq!(
            case.files(),
            ["config.toml", "library.db", "library.db-wal", "logs/x"]
        );
        for name in ["config.toml", "library.db"] {
            assert_eq!(case.text(name), "old");
        }
        assert_eq!(case.text("library.db-wal"), "old wal");
    }

    #[test]
    fn a_write_ahead_log_is_not_given_to_a_database_that_stays() {
        let entries = [
            TarEntry::File("plugin-databases/p/A.db", b"new"),
            TarEntry::File("plugin-databases/p/A.db-wal", b"new wal"),
        ];
        let case = Case::new(&entries).has("plugin-databases/p/A.db", "old");
        let summary = case.import(false).unwrap();
        assert_eq!(summary.files, 0);
        assert_eq!(case.files(), ["plugin-databases/p/A.db"]);
    }

    #[test]
    fn a_dry_run_checks_and_writes_nothing() {
        let run = |entries: &[TarEntry<'_>]| {
            let case = Case::new(entries);
            let result = import_native(NativeImportOptions {
                archive: case.dir.path().join("backup.tar.gz"),
                dest_files_dir: case.at("fresh"),
                force: false,
                dry_run: true,
            });
            assert!(!case.at("fresh").exists());
            result
        };
        let good = [TarEntry::File("config.toml", b"x")];
        assert_eq!(run(&good).unwrap().files, 1);
        assert!(run(&[TarEntry::File("master.key", b"x")]).is_err());
    }

    #[test]
    fn a_folder_in_the_way_is_an_error_before_anything_is_written() {
        let entries = [
            TarEntry::File("config.toml", b"new"),
            TarEntry::File("library.db", b"new"),
        ];
        let case = Case::new(&entries).has("library.db/x", "kept");
        assert!(case.import(true).is_err());
        assert_eq!(case.files(), ["library.db/x"]);
    }

    #[cfg(unix)]
    #[test]
    fn restored_files_are_private_and_a_link_is_replaced() {
        use std::os::unix::fs::PermissionsExt as _;
        let entries = [
            TarEntry::File("config.toml", b"new"),
            TarEntry::File("cache/a/b", b"x"),
        ];
        let case = Case::new(&entries).has("elsewhere", "kept");
        std::os::unix::fs::symlink(case.at("elsewhere"), case.at("config.toml")).unwrap();
        case.import(true).unwrap();
        assert_eq!(case.text("elsewhere"), "kept");
        assert_eq!(case.text("config.toml"), "new");
        let mode = |name: &str| {
            let found = std::fs::symlink_metadata(case.at(name)).unwrap();
            found.permissions().mode() & 0o777
        };
        assert_eq!(mode("config.toml"), 0o600);
        assert_eq!(mode("cache/a/b"), 0o600);
        assert_eq!(mode("cache/a"), 0o700);
    }
}
