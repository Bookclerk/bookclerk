//! Return `fetchTitle` files as streamed bodies from a guest scratch folder.
//!
//! Audience: Rust storefront authors implementing `fetch_title`. A fetch
//! reply names no paths: each file is a [`FetchedStream`] with a stable key
//! and a lazy [`FetchBody`] the host drains into its own cache, one file at a
//! time, in list order. Guests that must post-process a download (unzip,
//! decrypt, remux) do that work in a per-title [`FetchScratch`] folder under
//! their own `TMPDIR`, then hand each finished file back with
//! [`FetchScratch::file`]. The body opens the file on the host's first pull,
//! starts at the host's resume offset when the file still matches, and
//! removes the file once the host has read it to the end.
//!
//! A guest that streams straight from the network instead returns
//! [`FetchBody::lazy`] bodies of its own.
//!
//! See `docs/plugins/abi.md` (fetchTitle) for the host side.

use std::collections::HashMap;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};

use bookclerk_plugin_abi::{valid_fetch_key, PluginError};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncSeekExt, ReadBuf};

use crate::error::{Result, SdkError};
use crate::protocol::{FetchBody, FetchTitleParams, FetchedFileRole, FetchedStream};

/// Name of the folder under the guest's `TMPDIR` that holds every title's scratch folder.
pub const SCRATCH_ROOT_NAME: &str = "bookclerk-fetch";

/// How long an untouched title scratch folder survives before the next fetch
/// removes it as abandoned.
pub const SCRATCH_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// One title's scratch folder for a `fetchTitle` call, plus the host's resume offsets.
#[derive(Debug)]
pub struct FetchScratch {
    /// Absolute folder this title's downloads go into.
    dir: PathBuf,
    /// Bytes the host already holds, by file key.
    resume: HashMap<String, u64>,
}

impl FetchScratch {
    /// Opens (creating it if needed) the scratch folder for the title in `params`.
    ///
    /// The folder is `$TMPDIR/bookclerk-fetch/<sha-256 of the title id, 16 hex>`,
    /// so a retried fetch of the same title finds its partial downloads again.
    /// Sibling folders untouched for [`SCRATCH_MAX_AGE`] are removed first.
    ///
    /// # Arguments
    ///
    /// * `params` - The host's `fetchTitle` params (title id and resume list).
    ///
    /// # Returns
    ///
    /// The open scratch folder.
    ///
    /// # Errors
    ///
    /// Returns [`SdkError::Io`] when the folder cannot be created.
    pub fn open(params: &FetchTitleParams) -> Result<Self> {
        Self::open_in(&std::env::temp_dir(), params)
    }

    /// Like [`Self::open`], under `tmp` instead of the process temp folder.
    ///
    /// # Arguments
    ///
    /// * `tmp` - Folder that holds [`SCRATCH_ROOT_NAME`].
    /// * `params` - The host's `fetchTitle` params.
    ///
    /// # Returns
    ///
    /// The open scratch folder.
    ///
    /// # Errors
    ///
    /// Returns [`SdkError::Io`] when the folder cannot be created.
    pub fn open_in(tmp: &Path, params: &FetchTitleParams) -> Result<Self> {
        let root = tmp.join(SCRATCH_ROOT_NAME);
        std::fs::create_dir_all(&root)?;
        let digest = Sha256::digest(params.title_id.as_bytes());
        let name: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
        sweep_abandoned(&root, &name);
        let dir = root.join(name);
        std::fs::create_dir_all(&dir)?;
        // Touch the folder so a long fetch is not swept by a parallel one.
        let _ = std::fs::File::open(&dir).and_then(|f| f.set_modified(SystemTime::now()));
        let resume = params
            .resume
            .iter()
            .map(|r| (r.key.clone(), r.offset))
            .collect();
        Ok(Self { dir, resume })
    }

    /// The absolute scratch folder for this title.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Bytes of the file `key` the host already holds from an earlier attempt, if any.
    #[must_use]
    pub fn held(&self, key: &str) -> Option<u64> {
        self.resume.get(key).copied()
    }

    /// Hands back one finished file in the scratch folder as a streamed reply file.
    ///
    /// `size` is the file's length. When the host holds `offset` bytes of
    /// `key` and `offset` is at most that length, the body starts there
    /// (`start_offset = offset`); otherwise it starts at 0 and the host starts
    /// the file over. The file is opened on the first pull and removed once
    /// read to the end; a body dropped before the end leaves the file for the
    /// next attempt.
    ///
    /// # Arguments
    ///
    /// * `key` - Stable key (`[a-z0-9-]{1,64}`), such as `part-0003` or `cover`.
    /// * `role` - What the file is.
    /// * `path` - The finished file, inside [`Self::dir`].
    ///
    /// # Returns
    ///
    /// A [`FetchedStream`] with key, role, size, start offset and body set;
    /// the caller fills in title, duration and content type.
    ///
    /// # Errors
    ///
    /// Returns [`SdkError`] when `key` breaks the key rule, `path` is outside
    /// the scratch folder, or the file cannot be read.
    pub fn file(&self, key: &str, role: FetchedFileRole, path: &Path) -> Result<FetchedStream> {
        if !valid_fetch_key(key) {
            return Err(SdkError::message(format!("invalid fetch file key {key:?}")));
        }
        if !path.starts_with(&self.dir) {
            return Err(SdkError::message(format!(
                "fetch file {} is outside the title's scratch folder",
                path.display()
            )));
        }
        let size = std::fs::metadata(path)?.len();
        let start_offset = self.held(key).filter(|&held| held <= size).unwrap_or(0);
        Ok(FetchedStream {
            key: key.to_string(),
            role,
            size: Some(size),
            start_offset,
            body: scratch_body(path.to_path_buf(), start_offset),
            ..FetchedStream::default()
        })
    }
}

/// A lazy body over a scratch file: opens it at `offset` on the first pull,
/// removes it after the last byte.
///
/// # Arguments
///
/// * `path` - The file to stream.
/// * `offset` - Where the body starts.
///
/// # Returns
///
/// The body.
#[must_use]
pub fn scratch_body(path: PathBuf, offset: u64) -> FetchBody {
    FetchBody::lazy(move || async move {
        let mut file = tokio::fs::File::open(&path)
            .await
            .map_err(|err| PluginError::internal(format!("open fetched file: {err}")))?;
        if offset > 0 {
            file.seek(SeekFrom::Start(offset))
                .await
                .map_err(|err| PluginError::internal(format!("seek fetched file: {err}")))?;
        }
        let reader: bookclerk_plugin_abi::FetchReader = Box::pin(RemoveAtEnd {
            file,
            path: Some(path),
        });
        Ok(reader)
    })
}

/// Reads a scratch file and removes it once the reader reaches the end.
struct RemoveAtEnd {
    /// The open file.
    file: tokio::fs::File,
    /// The file's path until it has been removed.
    path: Option<PathBuf>,
}

impl AsyncRead for RemoveAtEnd {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.file).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = polled {
            if buf.filled().len() == before && buf.remaining() > 0 {
                if let Some(path) = self.path.take() {
                    if let Err(err) = std::fs::remove_file(&path) {
                        tracing::debug!(error = %err, "fetched scratch file not removed");
                    }
                }
            }
        }
        polled
    }
}

/// Removes title folders under `root` (other than `keep`) untouched for [`SCRATCH_MAX_AGE`].
fn sweep_abandoned(root: &Path, keep: &str) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        if entry.file_name().to_str() == Some(keep) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let old = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > SCRATCH_MAX_AGE);
        if old {
            if let Err(err) = std::fs::remove_dir_all(entry.path()) {
                tracing::debug!(error = %err, "abandoned fetch scratch not removed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_abi::FetchResume;
    use tokio::io::AsyncReadExt;

    fn params(title: &str, resume: Vec<FetchResume>) -> FetchTitleParams {
        FetchTitleParams {
            title_id: title.to_string(),
            resume,
            ..FetchTitleParams::default()
        }
    }

    async fn drain(stream: FetchedStream) -> Vec<u8> {
        let mut reader = stream.body.open().await.expect("open");
        let mut out = Vec::new();
        reader.read_to_end(&mut out).await.expect("read");
        out
    }

    #[tokio::test]
    async fn a_file_streams_whole_and_is_removed_after_the_end() {
        let tmp = tempfile::tempdir().expect("tmp");
        let scratch = FetchScratch::open_in(tmp.path(), &params("t1", vec![])).expect("open");
        let path = scratch.dir().join("0001.mp3");
        std::fs::write(&path, b"hello world").expect("write");
        let stream = scratch
            .file("part-0001", FetchedFileRole::Part, &path)
            .expect("file");
        assert_eq!(stream.size, Some(11));
        assert_eq!(stream.start_offset, 0);
        assert!(path.exists(), "nothing is opened before the first pull");
        assert_eq!(drain(stream).await, b"hello world");
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn a_held_prefix_resumes_and_a_longer_one_restarts() {
        let tmp = tempfile::tempdir().expect("tmp");
        let resume = vec![
            FetchResume {
                key: "part-0001".into(),
                offset: 6,
                validator: None,
            },
            FetchResume {
                key: "cover".into(),
                offset: 99,
                validator: None,
            },
        ];
        let scratch = FetchScratch::open_in(tmp.path(), &params("t2", resume)).expect("open");
        let part = scratch.dir().join("a");
        std::fs::write(&part, b"hello world").expect("write");
        let cover = scratch.dir().join("b");
        std::fs::write(&cover, b"jpeg").expect("write");
        let p = scratch
            .file("part-0001", FetchedFileRole::Part, &part)
            .expect("file");
        assert_eq!(p.start_offset, 6);
        assert_eq!(drain(p).await, b"world");
        let c = scratch
            .file("cover", FetchedFileRole::Cover, &cover)
            .expect("file");
        assert_eq!(c.start_offset, 0);
        assert_eq!(drain(c).await, b"jpeg");
    }

    #[tokio::test]
    async fn a_body_dropped_early_keeps_the_file() {
        let tmp = tempfile::tempdir().expect("tmp");
        let scratch = FetchScratch::open_in(tmp.path(), &params("t3", vec![])).expect("open");
        let path = scratch.dir().join("whole.m4b");
        std::fs::write(&path, vec![7u8; 4096]).expect("write");
        let stream = scratch
            .file("whole", FetchedFileRole::Whole, &path)
            .expect("file");
        let mut reader = stream.body.open().await.expect("open");
        let mut first = [0u8; 16];
        reader.read_exact(&mut first).await.expect("read");
        drop(reader);
        assert!(path.exists());
    }

    #[test]
    fn bad_keys_and_outside_paths_are_refused() {
        let tmp = tempfile::tempdir().expect("tmp");
        let scratch = FetchScratch::open_in(tmp.path(), &params("t4", vec![])).expect("open");
        let inside = scratch.dir().join("x");
        std::fs::write(&inside, b"x").expect("write");
        assert!(scratch
            .file("Part 1", FetchedFileRole::Part, &inside)
            .is_err());
        let outside = tmp.path().join("y");
        std::fs::write(&outside, b"y").expect("write");
        assert!(scratch
            .file("part-1", FetchedFileRole::Part, &outside)
            .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_same_title_reopens_the_same_folder_and_old_siblings_are_swept() {
        let tmp = tempfile::tempdir().expect("tmp");
        let a = FetchScratch::open_in(tmp.path(), &params("same", vec![])).expect("open");
        let b = FetchScratch::open_in(tmp.path(), &params("same", vec![])).expect("open");
        assert_eq!(a.dir(), b.dir());
        let stale = tmp.path().join(SCRATCH_ROOT_NAME).join("stale");
        std::fs::create_dir_all(&stale).expect("mkdir");
        let old = SystemTime::now() - SCRATCH_MAX_AGE - Duration::from_secs(60);
        std::fs::File::open(&stale)
            .and_then(|f| f.set_modified(old))
            .expect("age");
        let _ = FetchScratch::open_in(tmp.path(), &params("other", vec![])).expect("open");
        assert!(!stale.exists());
        assert!(a.dir().exists());
    }
}
