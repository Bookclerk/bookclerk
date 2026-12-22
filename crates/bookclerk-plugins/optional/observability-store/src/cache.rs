//! Copies of recent files on local disk, so most queries never wait on the
//! bucket.
//!
//! Files never change once written (a merge writes a new key), so a copy is
//! good for as long as its key exists. The cache keeps at most its cap in
//! bytes and evicts the least recently used copy first. It lives in the
//! guest's own folder (`$HOME/.cache`, which the host empties when the
//! plugin is over its disk grant); it is only a cache, so every failure to
//! read or write it falls back to the bucket.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bytes::Bytes;

use crate::files::parse_key;

/// The suffix of a copy being written; renamed into place when complete.
const PARTIAL: &str = ".partial";

/// One cached copy.
#[derive(Debug, Clone, Copy)]
struct Entry {
    /// Bytes on disk.
    size: u64,
    /// When it was last read or written, on the cache's own clock.
    used: u64,
}

/// A least-recently-used cache of files on local disk.
#[derive(Debug, Default)]
pub struct FileCache {
    /// The folder copies live in; `None` turns the cache off.
    dir: Option<PathBuf>,
    /// Most bytes kept.
    cap: Cell<u64>,
    /// Copies by file name.
    entries: RefCell<BTreeMap<String, Entry>>,
    /// Bytes the copies hold, with the half-written copies in `stuck`.
    total: Cell<u64>,
    /// Half-written copies whose delete failed, by file name, with their
    /// size: they still take room, so they count toward the cap until a
    /// later delete succeeds.
    stuck: RefCell<BTreeMap<String, u64>>,
    /// Counts uses, so entries order by recency.
    clock: Cell<u64>,
}

/// The file name a bucket key is cached under; `None` for a key not in the
/// shape the store writes (`<table>/<yyyy>/<mm>/<dd>/<hh>/<name>`, the date
/// folders all digits). Such a key holds no `_`, so swapping `/` for `_`
/// gives a flat name that maps back to exactly one key; a key with other
/// folders is read from the bucket every time rather than risk two keys
/// sharing one copy.
fn file_name(key: &str) -> Option<String> {
    parse_key(key)?;
    let segments: Vec<&str> = key.split('/').collect();
    let dated = segments.len() == 6
        && segments[1..5]
            .iter()
            .zip([4, 2, 2, 2])
            .all(|(part, len)| part.len() == len && part.bytes().all(|b| b.is_ascii_digit()));
    (dated && !key.contains('_')).then(|| key.replace('/', "_"))
}

/// The bucket key a cached file name stands for, when it is one
/// [`file_name`] gives.
fn key_of(name: &str) -> Option<String> {
    let key = name.replace('_', "/");
    (file_name(&key).as_deref() == Some(name)).then_some(key)
}

impl FileCache {
    /// A cache in `dir` holding at most `cap` bytes, picking up the copies
    /// already there (oldest modified as least recently used). `None`, a
    /// zero cap, a folder that cannot be made or one that cannot be read
    /// in full turns it off (copies it could not count would let it pass
    /// its cap).
    #[must_use]
    pub fn open(dir: Option<PathBuf>, cap: u64) -> Self {
        let dir = dir.filter(|dir| std::fs::create_dir_all(dir).is_ok());
        let mut cache = Self {
            dir,
            cap: Cell::new(cap),
            ..Self::default()
        };
        if !cache.scan() {
            cache.dir = None;
            cache.entries.borrow_mut().clear();
            cache.stuck.borrow_mut().clear();
            cache.total.set(0);
        }
        cache.evict();
        cache
    }

    /// Reads what an earlier process left in the folder; whether every
    /// entry could be read.
    fn scan(&self) -> bool {
        let Some(dir) = &self.dir else {
            return true;
        };
        let Ok(read) = std::fs::read_dir(dir) else {
            return false;
        };
        let mut found = Vec::new();
        for entry in read {
            let Ok(entry) = entry else {
                return false;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else {
                return false;
            };
            // A copy left half written is removed; a file the cache did not
            // name is not its own, so it is left alone and not counted.
            if name.ends_with(PARTIAL) && key_of(name.trim_end_matches(PARTIAL)).is_some() {
                self.drop_partial(&name, meta.len());
                continue;
            }
            if key_of(&name).is_none() {
                continue;
            }
            found.push((meta.modified().ok(), name, meta.len()));
        }
        found.sort();
        let mut entries = self.entries.borrow_mut();
        for (_, name, size) in found {
            let used = self.tick();
            self.total.set(self.total.get().saturating_add(size));
            entries.insert(name, Entry { size, used });
        }
        true
    }

    /// The next value of the use clock.
    fn tick(&self) -> u64 {
        let now = self.clock.get().saturating_add(1);
        self.clock.set(now);
        now
    }

    /// Whether the cache keeps anything.
    fn enabled(&self) -> Option<&Path> {
        self.dir.as_deref().filter(|_| self.cap.get() > 0)
    }

    /// Changes the cap, evicting copies past it.
    pub fn set_cap(&self, cap: u64) {
        self.cap.set(cap);
        self.evict();
    }

    /// Bytes the copies hold.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.total.get()
    }

    /// The copy of `key`, if the cache has it.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Bytes> {
        let dir = self.enabled()?;
        let name = file_name(key)?;
        if !self.entries.borrow().contains_key(&name) {
            return None;
        }
        match std::fs::read(dir.join(&name)) {
            Ok(bytes) => {
                let used = self.tick();
                if let Some(entry) = self.entries.borrow_mut().get_mut(&name) {
                    entry.used = used;
                }
                Some(Bytes::from(bytes))
            }
            Err(_) => {
                // A copy that is gone, or unreadable and now removed, gives
                // its room back; one that stays on disk keeps counting.
                let _ = self.forget_copy(&name);
                None
            }
        }
    }

    /// Keeps a copy of `key`'s `bytes`, unless it alone is past the cap.
    pub fn put(&self, key: &str, bytes: &[u8]) {
        let Some(dir) = self.enabled() else {
            return;
        };
        let Some(name) = file_name(key) else {
            return;
        };
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if size > self.cap.get() {
            return;
        }
        self.forget_copy(&name);
        // A copy that could not be deleted still takes its room, so nothing
        // new is kept until the old ones go.
        if !self.evict_to(self.cap.get().saturating_sub(size)) {
            return;
        }
        let partial_name = format!("{name}{PARTIAL}");
        // A half-written copy at this name that could not be deleted is
        // not written over: its counted size would no longer match.
        self.retry_stuck();
        if self.stuck.borrow().contains_key(&partial_name) {
            return;
        }
        let partial = dir.join(&partial_name);
        let written = std::fs::write(&partial, bytes)
            .and_then(|()| std::fs::rename(&partial, dir.join(&name)));
        if written.is_err() {
            let left = std::fs::metadata(&partial).map_or(0, |meta| meta.len());
            self.drop_partial(&partial_name, left);
            return;
        }
        let used = self.tick();
        self.entries.borrow_mut().insert(name, Entry { size, used });
        self.total.set(self.total.get().saturating_add(size));
    }

    /// Drops the copy of `key`, as its file is deleted from the bucket.
    pub fn remove(&self, key: &str) {
        let Some(name) = file_name(key) else {
            return;
        };
        self.forget_copy(&name);
    }

    /// Deletes the copy `name` and takes it out of the index; a copy that
    /// could not be deleted stays counted. Whether it is gone.
    fn forget_copy(&self, name: &str) -> bool {
        if !self.entries.borrow().contains_key(name) {
            return true;
        }
        if let Some(dir) = &self.dir {
            match std::fs::remove_file(dir.join(name)) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return false,
            }
        }
        self.forget(name)
    }

    /// Deletes the half-written copy `name` of `size` bytes; one that cannot
    /// be deleted is kept in `stuck` and counted, so the cap still holds.
    fn drop_partial(&self, name: &str, size: u64) {
        let Some(dir) = &self.dir else {
            return;
        };
        match std::fs::remove_file(dir.join(name)) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                let before = self.stuck.borrow_mut().insert(name.to_owned(), size);
                let total = self.total.get().saturating_sub(before.unwrap_or(0));
                self.total.set(total.saturating_add(size));
            }
        }
    }

    /// Tries again to delete the half-written copies whose delete failed,
    /// giving back the room of each one that goes.
    fn retry_stuck(&self) {
        let Some(dir) = &self.dir else {
            return;
        };
        let names: Vec<String> = self.stuck.borrow().keys().cloned().collect();
        for name in names {
            let gone = match std::fs::remove_file(dir.join(&name)) {
                Ok(()) => true,
                Err(err) => err.kind() == std::io::ErrorKind::NotFound,
            };
            if gone {
                if let Some(size) = self.stuck.borrow_mut().remove(&name) {
                    self.total.set(self.total.get().saturating_sub(size));
                }
            }
        }
    }

    /// Takes `name` out of the index; whether it was there.
    fn forget(&self, name: &str) -> bool {
        let Some(entry) = self.entries.borrow_mut().remove(name) else {
            return false;
        };
        self.total.set(self.total.get().saturating_sub(entry.size));
        true
    }

    /// Deletes the least recently used copies until the cap holds.
    fn evict(&self) {
        self.evict_to(self.cap.get());
    }

    /// Deletes the least recently used copies until at most `limit` bytes
    /// remain. Whether that holds: it stops at the first copy it cannot
    /// delete rather than try the same one again.
    fn evict_to(&self, limit: u64) -> bool {
        if self.total.get() > limit {
            self.retry_stuck();
        }
        if self.total.get() <= limit {
            return true;
        }
        // Ordered once, oldest first, so clearing many copies (a cap cut
        // to nothing) does not rescan the rest for every one.
        let mut oldest_first: Vec<(u64, String)> = self
            .entries
            .borrow()
            .iter()
            .map(|(name, entry)| (entry.used, name.clone()))
            .collect();
        oldest_first.sort_unstable();
        for (_, name) in oldest_first {
            if self.total.get() <= limit {
                return true;
            }
            if !self.forget_copy(&name) {
                return false;
            }
        }
        // Only half-written copies that could not be deleted are left, and
        // they still hold the room.
        self.total.get() <= limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key the store would write, numbered `seq`.
    fn key(seq: u64) -> String {
        format!("logs/2026/12/09/10/00000000000000000001-00000000000000000002-00000000000000ab-{seq:08}-4.parquet")
    }

    /// A fresh folder, deleted when the test ends (also when it fails).
    fn folder() -> (crate::test_dir::TempDir, PathBuf) {
        let dir = crate::test_dir::TempDir::new();
        let path = dir.path().join("cache");
        (dir, path)
    }

    #[test]
    fn keeps_recent_copies_within_the_cap() {
        let (_tmp, dir) = folder();
        let cache = FileCache::open(Some(dir.clone()), 10);
        cache.put(&key(1), b"aaaa");
        cache.put(&key(2), b"bbbb");
        assert_eq!(cache.get(&key(1)).as_deref(), Some(&b"aaaa"[..]));
        cache.put(&key(3), b"cccc");
        assert_eq!(cache.get(&key(2)), None, "least recently used goes first");
        assert_eq!(cache.bytes(), 8);
        cache.put(&key(4), b"far too large for it");
        assert_eq!(cache.get(&key(4)), None);
        cache.put("../../etc/passwd", b"x");
        assert_eq!(cache.get("../../etc/passwd"), None);
        cache.remove(&key(1));
        assert_eq!(cache.get(&key(1)), None);
        assert_eq!(cache.bytes(), 4);

        let half = format!("{}{PARTIAL}", file_name(&key(6)).expect("name"));
        std::fs::write(dir.join(&half), b"x").expect("stray");
        std::fs::write(dir.join("notes.txt"), b"x").expect("stray");
        let reopened = FileCache::open(Some(dir.clone()), 10);
        assert_eq!(reopened.get(&key(3)).as_deref(), Some(&b"cccc"[..]));
        assert_eq!(reopened.bytes(), 4);
        assert!(!dir.join(&half).exists(), "a half-written copy goes");
        assert!(
            dir.join("notes.txt").exists(),
            "a file it did not write stays"
        );
        reopened.set_cap(0);
        assert_eq!(reopened.bytes(), 0);
        reopened.put(&key(5), b"x");
        assert_eq!(reopened.get(&key(5)), None, "a zero cap keeps nothing");

        let off = FileCache::open(None, 10);
        off.put(&key(1), b"x");
        assert_eq!(off.get(&key(1)), None);
    }

    #[test]
    fn keys_outside_the_written_shape_are_not_cached() {
        let (_tmp, dir) = folder();
        let cache = FileCache::open(Some(dir), 100);
        let name = key(1);
        let name = name.rsplit('/').next().expect("name");
        // Both parse, and would flatten to one name with `/` swapped for `_`.
        for odd in [
            format!("logs/2026/12/09/a_b/{name}"),
            format!("logs/2026/12/09/a/b/{name}"),
            format!("logs/2026/12/9/10/{name}"),
        ] {
            assert!(parse_key(&odd).is_some());
            assert_eq!(file_name(&odd), None, "{odd}");
            cache.put(&odd, b"x");
            assert_eq!(cache.get(&odd), None);
        }
        assert_eq!(key_of(&file_name(&key(1)).expect("name")), Some(key(1)));
    }

    #[test]
    fn a_copy_deleted_behind_its_back_reads_as_a_miss() {
        let (_tmp, dir) = folder();
        let cache = FileCache::open(Some(dir.clone()), 100);
        cache.put(&key(1), b"aaaa");
        std::fs::remove_file(dir.join(file_name(&key(1)).expect("name"))).expect("rm");
        assert_eq!(cache.get(&key(1)), None);
        assert_eq!(cache.bytes(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_that_cannot_be_deleted_keeps_its_room() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, dir) = folder();
        let cache = FileCache::open(Some(dir.clone()), 8);
        cache.put(&key(1), b"aaaa");
        cache.put(&key(2), b"bbbb");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        // An administrator may delete in a read-only folder; nothing to see.
        let probe = dir.join("probe");
        let enforced = std::fs::write(&probe, b"x").is_err();
        let _ = std::fs::remove_file(&probe);
        if enforced {
            cache.set_cap(0);
            assert_eq!(cache.bytes(), 8, "copies still on disk stay counted");
            cache.set_cap(8);
            cache.put(&key(3), b"cccc");
            assert_eq!(cache.get(&key(3)), None, "no room is made, so nothing new");
            assert_eq!(cache.bytes(), 8);
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        cache.set_cap(4);
        assert_eq!(cache.bytes(), 4);
    }

    #[cfg(unix)]
    #[test]
    fn a_half_written_copy_that_cannot_be_deleted_keeps_its_room() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, dir) = folder();
        std::fs::create_dir_all(&dir).expect("folder");
        let half = dir.join(format!("{}{PARTIAL}", file_name(&key(1)).expect("name")));
        std::fs::write(&half, b"aaaaaaaa").expect("stray");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        let probe = dir.join("probe");
        let enforced = std::fs::write(&probe, b"x").is_err();
        let _ = std::fs::remove_file(&probe);
        let cache = FileCache::open(Some(dir.clone()), 8);
        if enforced {
            assert!(half.exists());
            assert_eq!(cache.bytes(), 8, "the half-written copy still counts");
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        cache.put(&key(2), b"bbbb");
        assert!(!half.exists(), "the next put deletes it");
        assert_eq!(cache.bytes(), 4);
        assert_eq!(cache.get(&key(2)).as_deref(), Some(&b"bbbb"[..]));
    }

    #[cfg(unix)]
    #[test]
    fn a_stuck_half_written_copy_is_not_written_over() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, dir) = folder();
        std::fs::create_dir_all(&dir).expect("folder");
        // A writable half-written copy in a folder that refuses deletes:
        // writing over it would work, and would change what it holds.
        let half = dir.join(format!("{}{PARTIAL}", file_name(&key(1)).expect("name")));
        std::fs::write(&half, b"aaaaaaaa").expect("stray");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        let probe = dir.join("probe");
        let enforced = std::fs::write(&probe, b"x").is_err();
        let _ = std::fs::remove_file(&probe);
        if enforced {
            let cache = FileCache::open(Some(dir.clone()), 16);
            assert_eq!(cache.bytes(), 8, "the stuck copy counts");
            cache.put(&key(1), b"zz");
            assert_eq!(
                std::fs::read(&half).expect("read"),
                b"aaaaaaaa",
                "the stuck copy is left as it is"
            );
            assert_eq!(cache.bytes(), 8, "and so is its count");
            assert_eq!(cache.get(&key(1)), None);
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_listed_turns_the_cache_off() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, dir) = folder();
        std::fs::create_dir_all(&dir).expect("folder");
        std::fs::write(dir.join(file_name(&key(1)).expect("name")), b"aaaa").expect("copy");
        // Writable but not listable: copies already there cannot be counted.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o300)).expect("chmod");
        let enforced = std::fs::read_dir(&dir).is_err();
        let cache = FileCache::open(Some(dir.clone()), 8);
        if enforced {
            cache.put(&key(2), b"bbbb");
            assert_eq!(cache.get(&key(2)), None, "nothing is kept");
            assert_eq!(cache.bytes(), 0);
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        if enforced {
            assert!(!dir.join(file_name(&key(2)).expect("name")).exists());
        }
    }

    #[test]
    fn nothing_new_is_kept_while_a_stuck_copy_holds_the_room() {
        let (_tmp, dir) = folder();
        std::fs::create_dir_all(&dir).expect("folder");
        // A folder where a half-written copy would be: deleting it as a
        // file fails, while writing other copies still works.
        let half = dir.join(format!("{}{PARTIAL}", file_name(&key(1)).expect("name")));
        std::fs::create_dir_all(half.join("inside")).expect("stray");
        let size = std::fs::metadata(&half).expect("meta").len();
        if size < 4 {
            // A file system that gives folders no size cannot show it.
            return;
        }
        let cache = FileCache::open(Some(dir.clone()), size.saturating_add(2));
        assert_eq!(cache.bytes(), size, "the stuck copy counts");
        cache.put(&key(2), b"bbbb");
        assert_eq!(cache.get(&key(2)), None, "no room is made, so nothing new");
        assert_eq!(cache.bytes(), size);
        // The same key's half-written path is not written over while stuck.
        cache.put(&key(1), b"aa");
        assert_eq!(cache.get(&key(1)), None);
        assert_eq!(cache.bytes(), size);
        std::fs::remove_dir_all(&half).expect("rm");
        cache.put(&key(2), b"bbbb");
        assert_eq!(cache.get(&key(2)).as_deref(), Some(&b"bbbb"[..]));
        assert_eq!(cache.bytes(), 4);
    }
}
