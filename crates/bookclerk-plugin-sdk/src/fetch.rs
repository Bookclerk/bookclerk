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
    resume: HashMap<String, (u64, Option<String>)>,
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
        // Canonical, so a path a download helper resolved (through a linked
        // temp folder) is still recognised as inside the folder.
        let dir = bookclerk_paths::canonicalize(&dir)?;
        // Touch the folder so a long fetch is not swept by a parallel one.
        let _ = set_dir_modified(&dir, SystemTime::now());
        let resume = params
            .resume
            .iter()
            .map(|r| (r.key.clone(), (r.offset, r.validator.clone())))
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
        self.resume.get(key).map(|(offset, _)| *offset)
    }

    /// Hands back one finished file in the scratch folder as a streamed reply file.
    ///
    /// `size` is the file's length, and the validator is the SHA-256 of its
    /// contents (`sha256:<hex>`). When the host holds `offset` bytes of `key`
    /// from an attempt with the same digest and `offset` is at most the
    /// length, the body starts there (`start_offset = offset`); otherwise it
    /// starts at 0 and the host starts the file over, so a re-download that
    /// changed, even to the same length, is never spliced onto the old bytes. The file is opened on the first pull and removed once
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
        let path = bookclerk_paths::canonicalize(path)?;
        if !path.starts_with(&self.dir) {
            return Err(SdkError::message(format!(
                "fetch file {} is outside the title's scratch folder",
                path.display()
            )));
        }
        let size = std::fs::metadata(&path)?.len();
        let validator = content_validator(&path)?;
        let start_offset = match self.resume.get(key) {
            Some((held, Some(echoed))) if *held <= size && *echoed == validator => *held,
            _ => 0,
        };
        Ok(FetchedStream {
            key: key.to_string(),
            role,
            size: Some(size),
            start_offset,
            validator: Some(validator),
            body: scratch_body(path, start_offset),
            ..FetchedStream::default()
        })
    }
}

/// The resume validator of a finished scratch file: `sha256:` and the hex
/// SHA-256 of its contents (71 bytes, within the validator limit).
///
/// # Arguments
///
/// * `path` - The file.
///
/// # Returns
///
/// The validator.
///
/// # Errors
///
/// Returns [`SdkError::Io`] when the file cannot be read.
fn content_validator(path: &Path) -> Result<String> {
    use std::io::Read as _;
    let mut hasher = Sha256::new();
    let mut file = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(buf.get(..n).unwrap_or_default());
    }
    let hex: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(format!("sha256:{hex}"))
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

/// One file a test drain read (see [`drain_fetch`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrainedFile {
    /// The file's key.
    pub key: String,
    /// Its role.
    pub role: FetchedFileRole,
    /// Where its body began.
    pub start_offset: u64,
    /// Its declared total length, when given.
    pub size: Option<u64>,
    /// Its validator, when given.
    pub validator: Option<String>,
    /// The bytes read, from `start_offset`.
    pub data: Vec<u8>,
}

/// What [`drain_fetch`] read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrainedFetch {
    /// Files read, in order; a cut file holds only the bytes before the cut.
    pub files: Vec<DrainedFile>,
    /// The key the drain was cut at, if any.
    pub cut_at: Option<String>,
    /// The resume list a host would send on the next attempt.
    pub resume: Vec<bookclerk_plugin_abi::FetchResume>,
}

/// Test kit: drains a `fetch_title` reply like the host, one file at a time
/// in list order, optionally stopping `key` after `after_bytes` bytes.
///
/// Matches the TypeScript SDK's `drainTestFetch` and the Python SDK's
/// `drain_fetch`, so storefront tests in every language exercise the same
/// resume path.
///
/// # Arguments
///
/// * `fetch` - The reply the storefront built.
/// * `cut` - `(key, after_bytes)` to cut that file and stop the drain.
///
/// # Returns
///
/// Every file read and the resume list for a retry.
///
/// # Errors
///
/// Returns [`SdkError`] when a body fails to open or read.
pub async fn drain_fetch(
    fetch: bookclerk_plugin_abi::PlainFetch,
    cut: Option<(&str, u64)>,
) -> Result<DrainedFetch> {
    use tokio::io::AsyncReadExt as _;
    let mut out = DrainedFetch::default();
    for file in fetch.files {
        let reader = file
            .body
            .open()
            .await
            .map_err(|err| SdkError::message(err.to_string()))?;
        let mut data = Vec::new();
        let limit = cut.filter(|(key, _)| *key == file.key).map(|(_, n)| n);
        match limit {
            Some(n) => {
                reader.take(n).read_to_end(&mut data).await?;
                out.cut_at = Some(file.key.clone());
            }
            None => {
                let mut reader = reader;
                reader.read_to_end(&mut data).await?;
            }
        }
        let held = u64::try_from(data.len()).unwrap_or(u64::MAX);
        out.resume.push(bookclerk_plugin_abi::FetchResume {
            key: file.key.clone(),
            offset: file.start_offset.saturating_add(held),
            validator: file.validator.clone(),
        });
        out.files.push(DrainedFile {
            key: file.key,
            role: file.role,
            start_offset: file.start_offset,
            size: file.size,
            validator: file.validator,
            data,
        });
        if out.cut_at.is_some() {
            break;
        }
    }
    Ok(out)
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

/// Sets a folder's modification time.
///
/// Windows opens a folder only with backup semantics, and setting its time
/// needs attribute-write access, so a plain read-only open would fail there.
///
/// # Arguments
///
/// * `dir` - The folder.
/// * `when` - Its new modification time.
///
/// # Errors
///
/// Returns the I/O error opening the folder or setting its time.
fn set_dir_modified(dir: &Path, when: SystemTime) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS, which
        // opening a folder requires.
        opts.access_mode(0x0100).custom_flags(0x0200_0000);
    }
    #[cfg(not(windows))]
    opts.read(true);
    opts.open(dir)?.set_modified(when)
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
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

    fn digest(bytes: &[u8]) -> String {
        let hex: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("sha256:{hex}")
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
    async fn a_held_prefix_resumes_and_a_longer_or_changed_one_restarts() {
        let tmp = tempfile::tempdir().expect("tmp");
        let resume = vec![
            FetchResume {
                key: "part-0001".into(),
                offset: 6,
                validator: Some(digest(b"hello world")),
            },
            FetchResume {
                key: "cover".into(),
                offset: 99,
                validator: Some(digest(b"jpeg")),
            },
            // Same offset and length, but the earlier file had other bytes.
            FetchResume {
                key: "part-0002".into(),
                offset: 3,
                validator: Some(digest(b"HELLO WORLD")),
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
        let changed = scratch.dir().join("c");
        std::fs::write(&changed, b"hello world").expect("write");
        let p2 = scratch
            .file("part-0002", FetchedFileRole::Part, &changed)
            .expect("file");
        assert_eq!(p2.start_offset, 0, "a changed file starts over");
        assert_eq!(p2.validator, Some(digest(b"hello world")));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_temp_folder_accepts_resolved_paths_and_refuses_escapes() {
        let tmp = tempfile::tempdir().expect("tmp");
        let real = tmp.path().join("real");
        std::fs::create_dir(&real).expect("real");
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&real, &link).expect("link");
        let scratch = FetchScratch::open_in(&link, &params("t6", vec![])).expect("open");
        let named = scratch.dir().join("a.mp3");
        std::fs::write(&named, b"x").expect("write");
        let resolved = named.canonicalize().expect("canonical");
        scratch
            .file("part-0001", FetchedFileRole::Part, &resolved)
            .expect("a resolved path is inside");
        let outside = tmp.path().join("outside.mp3");
        std::fs::write(&outside, b"x").expect("write");
        let escape = scratch.dir().join("escape.mp3");
        std::os::unix::fs::symlink(&outside, &escape).expect("escape");
        assert!(scratch
            .file("part-0002", FetchedFileRole::Part, &escape)
            .is_err());
    }

    #[tokio::test]
    async fn the_test_drain_cuts_and_the_retry_resumes_from_the_scratch_file() {
        let tmp = tempfile::tempdir().expect("tmp");
        let scratch = FetchScratch::open_in(tmp.path(), &params("t5", vec![])).expect("open");
        let path = scratch.dir().join("whole.m4b");
        std::fs::write(&path, b"0123456789").expect("write");
        let reply = bookclerk_plugin_abi::PlainFetch {
            files: vec![scratch
                .file("whole", FetchedFileRole::Whole, &path)
                .expect("file")],
            ..Default::default()
        };
        let first = drain_fetch(reply, Some(("whole", 4))).await.expect("drain");
        assert_eq!(first.cut_at.as_deref(), Some("whole"));
        assert_eq!(first.resume[0].offset, 4);
        assert!(path.exists(), "a cut file stays for the retry");
        let scratch =
            FetchScratch::open_in(tmp.path(), &params("t5", first.resume.clone())).expect("open");
        let reply = bookclerk_plugin_abi::PlainFetch {
            files: vec![scratch
                .file("whole", FetchedFileRole::Whole, &path)
                .expect("file")],
            ..Default::default()
        };
        let second = drain_fetch(reply, None).await.expect("drain");
        assert_eq!(second.files[0].start_offset, 4);
        let mut all = first.files[0].data.clone();
        all.extend_from_slice(&second.files[0].data);
        assert_eq!(all, b"0123456789");
        assert!(!path.exists());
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

    #[test]
    fn the_same_title_reopens_the_same_folder_and_old_siblings_are_swept() {
        let tmp = tempfile::tempdir().expect("tmp");
        let a = FetchScratch::open_in(tmp.path(), &params("same", vec![])).expect("open");
        let b = FetchScratch::open_in(tmp.path(), &params("same", vec![])).expect("open");
        assert_eq!(a.dir(), b.dir());
        let stale = tmp.path().join(SCRATCH_ROOT_NAME).join("stale");
        std::fs::create_dir_all(&stale).expect("mkdir");
        let old = SystemTime::now() - SCRATCH_MAX_AGE - Duration::from_secs(60);
        set_dir_modified(&stale, old).expect("age");
        let _ = FetchScratch::open_in(tmp.path(), &params("other", vec![])).expect("open");
        assert!(!stale.exists());
        assert!(a.dir().exists());
    }
}
