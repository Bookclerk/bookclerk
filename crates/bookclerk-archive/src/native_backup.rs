//! Reading the `.tar.gz` that `bookclerk export native` writes.
//!
//! A backup someone hands an operator is untrusted input, and importing one
//! writes into the files folder, beside `master.key` and
//! `node-identity.json`. So a backup may hold only the names an export
//! produces ([`BackupKind`]), as regular files, within [`BackupLimits`]. One
//! entry outside that refuses the whole archive: an export never writes one.
//!
//! [`read_backup`] opens no file. The importer runs it once to check
//! everything and again to write, and the `native_backup` fuzz target runs it
//! over bytes in memory.

use std::cell::Cell;
use std::io::{self, Read};
use std::rc::Rc;

use flate2::read::GzDecoder;
use tar::EntryType;

use crate::path::{EntryPath, FoldedNames, NameClash, PathRefusal};
use crate::MAX_REFUSED_NAME_CHARS;

/// Bytes of tar headers, long names and padding one entry may take.
const ENTRY_OVERHEAD: u64 = 64 * 1024;

/// Bytes of overhead per allowed entry the whole archive may take, on top of
/// its file contents.
const MEAN_OVERHEAD: u64 = 4 * 1024;

/// Most bytes `manifest.json` may hold.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

/// Most bytes `config.toml` or a `plugin.toml` may hold.
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

/// What a file in a backup is, which its name decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    /// `manifest.json`: what the export packaged, and its format version.
    Manifest,
    /// `config.toml`.
    Config,
    /// `library.db`.
    Library,
    /// `plugins/plugin.toml` or `plugins/<folder>/plugin.toml`.
    PluginManifest,
    /// A file under `cache/`.
    Cache,
    /// A file under `logs/`.
    Log,
    /// A file under `plugin-databases/`.
    PluginDatabase,
}

impl BackupKind {
    /// The kind of the file at `path`, or `None` when an export never writes
    /// there. Names are compared exactly, so `Config.toml` is not one.
    fn of(path: &EntryPath) -> Option<Self> {
        let parts: Vec<&str> = path.components().collect();
        match parts.as_slice() {
            ["manifest.json"] => Some(Self::Manifest),
            ["config.toml"] => Some(Self::Config),
            ["library.db"] => Some(Self::Library),
            ["plugins", "plugin.toml"] | ["plugins", _, "plugin.toml"] => {
                Some(Self::PluginManifest)
            }
            ["cache", _, ..] => Some(Self::Cache),
            ["logs", _, ..] => Some(Self::Log),
            ["plugin-databases", _, ..] => Some(Self::PluginDatabase),
            _ => None,
        }
    }

    /// Most bytes one file of this kind may hold, whatever the archive's own
    /// limits are.
    fn max_bytes(self) -> u64 {
        match self {
            Self::Manifest => MAX_MANIFEST_BYTES,
            Self::Config | Self::PluginManifest => MAX_CONFIG_BYTES,
            Self::Library | Self::Cache | Self::Log | Self::PluginDatabase => u64::MAX,
        }
    }
}

/// One file a backup may hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupFile {
    /// Where it goes under the files folder.
    pub path: EntryPath,
    /// What it is.
    pub kind: BackupKind,
    /// Its size in bytes.
    pub size: u64,
}

/// The caps one backup is read under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupLimits {
    /// Most entries, folders included.
    pub max_entries: u32,
    /// Most bytes all files may hold together.
    pub max_total_bytes: u64,
}

impl BackupLimits {
    /// The caps an import uses: 200,000 entries and 64 GiB.
    pub const DEFAULT: Self = Self {
        max_entries: 200_000,
        max_total_bytes: 64 * 1024 * 1024 * 1024,
    };
}

/// Why a file may not be in a backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BackupRefusal {
    /// The name could leave the folder, or is one some system can't store.
    #[error("{0}")]
    Path(#[from] PathRefusal),
    /// The name clashes with an earlier file's.
    #[error("{0}")]
    Clash(#[from] NameClash),
    /// An export never writes a file of this name.
    #[error("not a file a backup may hold")]
    NotAllowed,
    /// A link, a device, a pipe or a sparse file.
    #[error("not a regular file")]
    NotRegular,
    /// The file is larger than its kind may be.
    #[error("too large for its kind of file")]
    TooLarge,
}

/// Why a backup was not read.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    /// The gzip or tar structure is broken or cut short.
    #[error("the archive is damaged: {0}")]
    Corrupt(io::Error),
    /// An entry that must not be there.
    #[error("refused `{name}`: {reason}")]
    Refused {
        /// The entry's name, escaped and cut to a printable length.
        name: String,
        /// What is wrong with it.
        reason: BackupRefusal,
    },
    /// More entries than [`BackupLimits::max_entries`].
    #[error("the archive lists too many entries")]
    TooManyEntries,
    /// More bytes than [`BackupLimits::max_total_bytes`].
    #[error("the archive holds too much data")]
    TooMuchData,
    /// Reading a file's bytes, or the caller's use of them, failed.
    #[error("{0}")]
    File(io::Error),
}

/// The files admitted to one backup so far.
///
/// The exporter admits each file through this too, so it never writes an
/// archive the importer refuses.
#[derive(Debug, Default)]
pub struct BackupNames {
    /// Names taken.
    names: FoldedNames,
}

impl BackupNames {
    /// An empty backup.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Admits one more file.
    ///
    /// # Arguments
    ///
    /// * `name` - Its name in the archive, as raw bytes.
    /// * `size` - Its size in bytes.
    ///
    /// # Errors
    ///
    /// Returns the [`BackupRefusal`] when the file may not be there.
    pub fn admit(&mut self, name: &[u8], size: u64) -> Result<BackupFile, BackupRefusal> {
        let path = EntryPath::admit_bytes(name)?;
        let kind = BackupKind::of(&path).ok_or(BackupRefusal::NotAllowed)?;
        if size > kind.max_bytes() {
            return Err(BackupRefusal::TooLarge);
        }
        self.names.insert(&path)?;
        Ok(BackupFile { path, kind, size })
    }
}

/// Reads a backup from its first byte to its last, handing each file to
/// `visit`.
///
/// Sizes come from the headers, are checked before a byte is handed over, and
/// must match what follows. Folder entries are checked and passed over.
///
/// # Arguments
///
/// * `reader` - The `.tar.gz` bytes.
/// * `limits` - The caps for this backup.
/// * `visit` - Called with each file and a reader over its bytes. What it
///   leaves unread is skipped.
///
/// # Errors
///
/// Returns a [`BackupError`] at the first thing wrong. Files visited before
/// it say nothing about the archive as a whole.
pub fn read_backup<R, F>(reader: R, limits: &BackupLimits, mut visit: F) -> Result<(), BackupError>
where
    R: Read,
    F: FnMut(&BackupFile, &mut dyn Read) -> io::Result<()>,
{
    let allowance = Rc::new(Cell::new(ENTRY_OVERHEAD));
    let mut archive = tar::Archive::new(Metered {
        inner: GzDecoder::new(reader),
        entry: Rc::clone(&allowance),
        all: limits
            .max_total_bytes
            .saturating_add(u64::from(limits.max_entries).saturating_mul(MEAN_OVERHEAD))
            .saturating_add(ENTRY_OVERHEAD),
    });
    let mut names = BackupNames::new();
    let mut entries: u32 = 0;
    let mut total: u64 = 0;
    for entry in archive.entries().map_err(BackupError::Corrupt)? {
        let mut entry = entry.map_err(BackupError::Corrupt)?;
        entries = entries.saturating_add(1);
        if entries > limits.max_entries {
            return Err(BackupError::TooManyEntries);
        }
        let name = entry.path_bytes().into_owned();
        let refuse = |reason| BackupError::Refused {
            name: printable(&name),
            reason,
        };
        let size = entry.size();
        match entry.header().entry_type() {
            EntryType::Regular => {}
            EntryType::Directory if size == 0 => {
                EntryPath::admit_bytes(&name).map_err(|reason| refuse(reason.into()))?;
                continue;
            }
            _ => return Err(refuse(BackupRefusal::NotRegular)),
        }
        let file = names.admit(&name, size).map_err(refuse)?;
        total = total.saturating_add(size);
        if total > limits.max_total_bytes {
            return Err(BackupError::TooMuchData);
        }
        allowance.set(size.saturating_add(ENTRY_OVERHEAD));
        let mut data = Counted {
            inner: &mut entry,
            read: 0,
        };
        visit(&file, &mut data).map_err(BackupError::File)?;
        io::copy(&mut data, &mut io::sink()).map_err(BackupError::Corrupt)?;
        if data.read != size {
            return Err(BackupError::Corrupt(io::ErrorKind::UnexpectedEof.into()));
        }
        allowance.set(ENTRY_OVERHEAD);
    }
    // The tar ends before the gzip stream does. Reading on to its trailer
    // checks the checksum of everything above.
    allowance.set(ENTRY_OVERHEAD);
    io::copy(&mut archive.into_inner(), &mut io::sink()).map_err(BackupError::Corrupt)?;
    Ok(())
}

/// An entry's raw name for a message: escaped, and cut to a fixed length.
fn printable(name: &[u8]) -> String {
    String::from_utf8_lossy(name)
        .chars()
        .take(MAX_REFUSED_NAME_CHARS)
        .flat_map(char::escape_debug)
        .collect()
}

/// A reader that fails once an entry, or the whole archive, has taken more
/// than its share. Without it a long-name record could claim gigabytes, all
/// of which the tar reader would hold in memory.
struct Metered<R> {
    /// The decompressed stream.
    inner: R,
    /// Bytes the current entry may still take, refilled by the walk.
    entry: Rc<Cell<u64>>,
    /// Bytes the archive may still take.
    all: u64,
}

impl<R: Read> Read for Metered<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let left = self.entry.get().min(self.all);
        let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        if want == 0 {
            return Err(io::Error::other("an entry is larger than it may be"));
        }
        let n = self.inner.read(&mut buf[..want])?;
        let taken = u64::try_from(n).unwrap_or(u64::MAX);
        self.entry.set(self.entry.get().saturating_sub(taken));
        self.all = self.all.saturating_sub(taken);
        Ok(n)
    }
}

/// A reader that counts the bytes read through it.
struct Counted<R> {
    /// The entry.
    inner: R,
    /// Bytes read so far.
    read: u64,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read = self
            .read
            .saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{gzip, tar_of, TarEntry};

    /// Small caps, so each is easy to pass.
    const LIMITS: BackupLimits = BackupLimits {
        max_entries: 8,
        max_total_bytes: 8 * 1024 * 1024,
    };

    /// The names `bytes` holds, or why it is refused.
    fn read(bytes: &[u8]) -> Result<Vec<String>, BackupError> {
        let mut seen = Vec::new();
        read_backup(bytes, &LIMITS, |file, data| {
            io::copy(data, &mut io::sink())?;
            seen.push(file.path.as_str().to_owned());
            Ok(())
        })?;
        Ok(seen)
    }

    /// Why a backup holding just `entry` is refused.
    fn refusal(entry: TarEntry<'_>) -> BackupRefusal {
        match read(&gzip(&tar_of(&[entry]))) {
            Err(BackupError::Refused { reason, .. }) => reason,
            other => panic!("{entry:?} gave {other:?}"),
        }
    }

    #[test]
    fn admits_every_name_an_export_writes() {
        let names = [
            "manifest.json",
            "config.toml",
            "library.db",
            "plugins/plugin.toml",
            "plugins/echo/plugin.toml",
            "cache/a/b.bin",
            "logs/x.log",
            "plugin-databases/echo/db.sqlite-wal",
        ];
        let entries: Vec<_> = names.iter().map(|n| TarEntry::File(n, b"x")).collect();
        assert_eq!(read(&gzip(&tar_of(&entries))).unwrap(), names);
        assert!(read(&gzip(&tar_of(&[TarEntry::Dir("cache/")])))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn refuses_names_an_export_never_writes() {
        for name in [
            "master.key",
            "node-identity.json",
            "library.db-wal",
            "Config.toml",
            "cache",
            "plugins/echo/guest.js",
            "plugins/a/b/plugin.toml",
            "backups/x",
        ] {
            assert_eq!(
                refusal(TarEntry::File(name, b"x")),
                BackupRefusal::NotAllowed,
                "{name}"
            );
        }
        for name in ["../config.toml", "/config.toml", "cache/../master.key"] {
            assert!(
                matches!(refusal(TarEntry::File(name, b"x")), BackupRefusal::Path(_)),
                "{name}"
            );
        }
        assert!(matches!(
            refusal(TarEntry::Dir("../up/")),
            BackupRefusal::Path(_)
        ));
    }

    #[test]
    fn refuses_links_pipes_and_names_used_twice() {
        for entry in [
            TarEntry::Symlink("cache/x", "/etc/passwd"),
            TarEntry::HardLink("config.toml", "library.db"),
            TarEntry::Fifo("logs/x"),
        ] {
            assert_eq!(refusal(entry), BackupRefusal::NotRegular);
        }
        let twice = tar_of(&[
            TarEntry::File("cache/a", b"1"),
            TarEntry::File("cache/A", b"2"),
        ]);
        assert!(matches!(
            read(&gzip(&twice)),
            Err(BackupError::Refused {
                reason: BackupRefusal::Clash(_),
                ..
            })
        ));
    }

    #[test]
    fn stops_at_each_cap() {
        let many = [TarEntry::Dir("cache/"); 9];
        assert!(matches!(
            read(&gzip(&tar_of(&many))),
            Err(BackupError::TooManyEntries)
        ));
        let big = vec![0; 5 * 1024 * 1024];
        assert_eq!(
            refusal(TarEntry::File("config.toml", &big)),
            BackupRefusal::TooLarge
        );
        let two = tar_of(&[
            TarEntry::File("cache/a", &big),
            TarEntry::File("cache/b", &big),
        ]);
        assert!(matches!(read(&gzip(&two)), Err(BackupError::TooMuchData)));
    }

    #[test]
    fn a_long_name_record_can_not_fill_memory() {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(EntryType::GNULongName);
        header.set_size(4 * 1024 * 1024);
        header.set_cksum();
        let mut tar = header.as_bytes().to_vec();
        tar.resize(4 * 1024 * 1024, b'a');
        assert!(matches!(read(&gzip(&tar)), Err(BackupError::Corrupt(_))));
    }

    #[test]
    fn refuses_a_cut_or_altered_archive() {
        let whole = gzip(&tar_of(&[TarEntry::File("cache/a", &[7; 3000])]));
        for cut in [0, 5, whole.len() / 2, whole.len() - 1] {
            assert!(
                matches!(read(&whole[..cut]), Err(BackupError::Corrupt(_))),
                "cut at {cut}"
            );
        }
        let mut altered = whole.clone();
        let checksum = altered.len() - 8;
        altered[checksum] ^= 1;
        assert!(matches!(read(&altered), Err(BackupError::Corrupt(_))));
        // The tar inside is cut, the gzip around it is whole.
        let tar = tar_of(&[TarEntry::File("cache/a", &[7; 3000])]);
        assert!(matches!(
            read(&gzip(&tar[..1024])),
            Err(BackupError::Corrupt(_))
        ));
    }
}
