//! Shared oracle for the `native_backup` fuzz target and the
//! `bookclerk-archive` corpus replay test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is a backup someone gave an operator, tried as it is and as the
//! tar inside a whole gzip stream, so mutations get past the checksum. The
//! invariants: two reads agree; every file handed over has a name on a list
//! written apart from the crate's, stays under the entry, size and total
//! caps, and hands over exactly the bytes its header states; and no two names
//! differ only by case.

use std::collections::HashSet;
use std::io::Write as _;

use bookclerk_archive::{read_backup, BackupError, BackupKind, BackupLimits};
use flate2::{write::GzEncoder, Compression};

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;

/// The limits the oracle reads under: small, so caps are reached.
pub const LIMITS: BackupLimits = BackupLimits {
    max_entries: 64,
    max_total_bytes: 2 * 1024 * 1024,
};

/// Whether an export writes a file of this name, by a rule written apart from
/// the crate's.
fn may_restore(name: &str) -> bool {
    if name.contains(['\\', ':', '\0'])
        || name.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return false;
    }
    if matches!(name, "manifest.json" | "config.toml" | "library.db") {
        return true;
    }
    match name.split_once('/') {
        Some(("cache" | "logs" | "plugin-databases", _)) => true,
        Some(("plugins", rest)) => {
            rest == "plugin.toml"
                || rest
                    .strip_suffix("/plugin.toml")
                    .is_some_and(|folder| !folder.contains('/'))
        }
        _ => false,
    }
}

/// Files handed over: each name with its bytes.
type Files = Vec<(String, Vec<u8>)>;

/// One read: the files handed over, and whether the archive was accepted.
fn read(archive: &[u8]) -> (Files, Result<(), BackupError>) {
    let mut files = Vec::new();
    let result = read_backup(archive, &LIMITS, |file, data| {
        let mut bytes = Vec::new();
        data.read_to_end(&mut bytes)?;
        assert!(u64::try_from(bytes.len()).expect("len") <= file.size);
        assert_eq!(
            file.kind == BackupKind::Manifest,
            file.path.as_str() == "manifest.json"
        );
        files.push((file.path.as_str().to_owned(), bytes, file.size));
        Ok(())
    });
    if result.is_ok() {
        for (name, bytes, size) in &files {
            assert_eq!(
                u64::try_from(bytes.len()).expect("len"),
                *size,
                "{name} is cut"
            );
        }
    }
    let files = files.into_iter().map(|(name, bytes, _)| (name, bytes));
    (files.collect(), result)
}

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The archive bytes, or those of the tar inside it.
///
/// # Returns
///
/// The names of the files restored from `data` as a tar, when it is accepted.
///
/// # Panics
///
/// When an invariant above does not hold.
pub fn check(data: &[u8]) -> Option<Vec<String>> {
    if data.len() > MAX_INPUT_BYTES {
        return None;
    }
    check_archive(data);
    let mut wrapped = GzEncoder::new(Vec::new(), Compression::fast());
    wrapped.write_all(data).expect("gzip");
    check_archive(&wrapped.finish().expect("gzip"))
}

/// Checks one whole archive, giving the names it restores if accepted.
fn check_archive(archive: &[u8]) -> Option<Vec<String>> {
    let (files, result) = read(archive);
    let (again, second) = read(archive);
    assert_eq!(files, again, "two reads differ");
    assert_eq!(result.is_ok(), second.is_ok());

    assert!(files.len() <= usize::try_from(LIMITS.max_entries).expect("cap"));
    let total: usize = files.iter().map(|(_, bytes)| bytes.len()).sum();
    assert!(u64::try_from(total).expect("total") <= LIMITS.max_total_bytes);
    let mut folded = HashSet::new();
    for (name, _) in &files {
        assert!(may_restore(name), "{name:?} may not be restored");
        assert!(folded.insert(name.to_ascii_lowercase()), "{name:?} twice");
    }
    result
        .is_ok()
        .then(|| files.into_iter().map(|(name, _)| name).collect())
}
