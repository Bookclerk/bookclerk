//! A temporary folder for tests, deleted when it is dropped.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Numbers the folders one test process makes, so no two share a path.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A fresh, empty folder under the system's temporary folder; it and
/// everything in it is deleted when the value is dropped (also when the
/// test fails).
pub(crate) struct TempDir {
    /// The folder's absolute path.
    path: PathBuf,
}

impl TempDir {
    /// Makes a new empty folder.
    ///
    /// # Panics
    ///
    /// Panics when the folder cannot be created, which fails the test.
    pub(crate) fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "bookclerk-observability-store-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        #[allow(clippy::expect_used)] // A test cannot go on without its folder.
        std::fs::create_dir(&path).expect("temporary folder");
        Self { path }
    }

    /// The folder's path.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
