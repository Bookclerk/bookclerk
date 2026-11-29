//! Drains a streamed `fetchTitle` reply into a folder the host owns.
//!
//! A storefront answers `fetchTitle` with metadata plus one lazy body per
//! file ([`bookclerk_plugin_abi::FetchedStream`]). The host pulls each body
//! in list order and writes it under a name it picks from the file's key, in
//! a folder no guest is granted, so nothing the guest does in its own
//! scratch can change which host file is read afterwards.
//!
//! When the acquire gives a resume folder ([`FetchOptions::resume_dir`]),
//! the files stay there between attempts at the same title, together with a
//! small manifest of each file's validator and size. The next attempt asks
//! the guest to resume each file at the bytes already held, and the guest
//! either continues from there or starts the file over.
//!
//! Writes are synchronous and positioned: the drain runs on the plugin's
//! vat thread, and a drain that is dropped mid-file (a cancelled acquire)
//! leaves no write in flight, only a file whose bytes are a prefix of the
//! stream. That is what the next attempt resumes from.

use std::collections::BTreeMap;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use bookclerk_plugin_abi::{
    valid_fetch_key, FetchResume, FetchedStream, LimitExceeded, PluginError,
};
use bookclerk_source::FetchOptions;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

/// Name of the manifest kept beside the files in a resume folder. Keys are
/// `[a-z0-9-]` only, so no file key can be spelled like it.
const MANIFEST: &str = "resume.json";

/// Name of the folder under `cache_dir` a fetch without a resume folder
/// drains into.
const FETCHED: &str = "fetched";

/// Largest read from a body before the cancel flag and the budget are
/// checked again, in bytes.
const CHUNK_BYTES: usize = 1024 * 1024;

/// What the host knows about one held file from the attempt that wrote it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Held {
    /// The guest's `validator` for the file then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    validator: Option<String>,
    /// The guest's declared total `size` of the file then, in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
}

/// The resume folder's manifest: what each held file is, by key.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Manifest {
    /// Held files by key.
    #[serde(default)]
    files: BTreeMap<String, Held>,
}

/// Where one `fetchTitle` drains its files, and what bounds the drain.
#[derive(Debug, Clone)]
pub(crate) struct FetchDrain {
    /// Folder the files are written to; host-owned, never granted to a
    /// guest.
    dir: PathBuf,
    /// Whether `dir` is kept between attempts, so files resume.
    resumable: bool,
    /// The acquire's cancel flag, when it has one.
    cancel: Option<Arc<AtomicBool>>,
    /// Most bytes this attempt may write, when bounded.
    max_bytes: Option<u64>,
}

impl FetchDrain {
    /// The drain for one fetch with `opts`: into its resume folder when it
    /// has one, otherwise into a fresh `fetched` folder under `cache_dir`.
    ///
    /// # Arguments
    ///
    /// * `opts` - The acquire's fetch options.
    ///
    /// # Returns
    ///
    /// The drain; nothing is created until [`Self::prepare`].
    pub(crate) fn new(opts: &FetchOptions) -> Self {
        let (dir, resumable) = match &opts.resume_dir {
            Some(dir) => (dir.clone(), true),
            None => (opts.cache_dir.join(FETCHED), false),
        };
        Self {
            dir,
            resumable,
            cancel: opts.cancel.clone(),
            max_bytes: opts.max_cache_bytes,
        }
    }

    /// Creates the folder and reads what an earlier attempt left in it.
    ///
    /// A folder that is not kept between attempts is emptied first. In a
    /// resume folder, a held file is offered for resuming only when the
    /// manifest names a validator or a size for it (so a changed file can be
    /// told apart) and it holds at least one byte.
    ///
    /// # Returns
    ///
    /// The resume entries to send with the fetch.
    ///
    /// # Errors
    ///
    /// Returns an error when the folder cannot be created or emptied.
    pub(crate) fn prepare(&self) -> std::io::Result<Vec<FetchResume>> {
        if !self.resumable {
            match std::fs::remove_dir_all(&self.dir) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        std::fs::create_dir_all(&self.dir)?;
        if !self.resumable {
            return Ok(Vec::new());
        }
        let manifest = self.read_manifest();
        // Rewriting the manifest marks the folder as in use (its time is
        // what the acquire's pruning of untouched folders judges), before
        // the guest starts downloading.
        self.write_manifest(&manifest)
            .map_err(|err| std::io::Error::other(err.message))?;
        let mut resume = Vec::new();
        for (key, held) in manifest.files {
            if !valid_fetch_key(&key) || (held.validator.is_none() && held.size.is_none()) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(self.dir.join(&key)) else {
                continue;
            };
            if !meta.is_file() || meta.len() == 0 {
                continue;
            }
            resume.push(FetchResume {
                key,
                offset: meta.len(),
                validator: held.validator,
            });
        }
        Ok(resume)
    }

    /// Where the file with `key` is written.
    ///
    /// # Arguments
    ///
    /// * `key` - A key [`bookclerk_plugin_abi::validate_plain_fetch`] has
    ///   accepted.
    ///
    /// # Returns
    ///
    /// The file's path in the drain folder.
    pub(crate) fn path_of(&self, key: &str) -> PathBuf {
        self.dir.join(key)
    }

    /// Pulls every file's body into the folder, one at a time, in list
    /// order.
    ///
    /// # Arguments
    ///
    /// * `files` - The validated reply's files; each body is taken.
    /// * `resume` - The entries [`Self::prepare`] returned and the guest was
    ///   sent.
    ///
    /// # Errors
    ///
    /// * `cancelled` when the acquire's cancel flag is set.
    /// * `limit_exceeded` when the files would pass the budget, judged from
    ///   a declared size before the body is opened, or from the bytes that
    ///   arrive.
    /// * `invalid_params` when a body starts at an offset the host did not
    ///   offer, resumes a file whose validator or size changed, or runs past
    ///   its declared size. That file's held bytes are discarded, so the
    ///   next attempt starts it over.
    /// * `unavailable` when a body fails mid-stream or ends short of its
    ///   declared size; what arrived is kept for the next attempt.
    pub(crate) async fn drain(
        &self,
        files: &mut [FetchedStream],
        resume: &[FetchResume],
    ) -> std::result::Result<(), PluginError> {
        let mut manifest = if self.resumable {
            self.read_manifest()
        } else {
            Manifest::default()
        };
        let mut written = 0u64;
        // The budget grows by every held byte a body overwrites: held bytes
        // already count as used scratch, so a file the guest starts over is
        // not charged twice.
        let mut max = self.max_bytes;
        for file in files.iter_mut() {
            self.check_cancel()?;
            let offered = resume.iter().find(|entry| entry.key == file.key);
            if let Err(err) = check_start(file, offered, manifest.files.get(&file.key)) {
                self.discard(&mut manifest, &file.key);
                return Err(err);
            }
            let held = std::fs::symlink_metadata(self.path_of(&file.key))
                .ok()
                .filter(std::fs::Metadata::is_file)
                .map_or(0, |meta| meta.len());
            let freed = held.saturating_sub(file.start_offset);
            max = max.map(|max| max.saturating_add(freed));
            if let (Some(size), Some(max)) = (file.size, max) {
                let incoming = size.saturating_sub(file.start_offset);
                if written.saturating_add(incoming) > max {
                    // Too big for this attempt: whatever is held of it goes,
                    // so the scratch it took is free for the next one.
                    if file.start_offset == 0 {
                        self.discard(&mut manifest, &file.key);
                    }
                    return Err(over_budget(max, written.saturating_add(incoming)));
                }
            }
            if self.resumable {
                manifest.files.insert(
                    file.key.clone(),
                    Held {
                        validator: file.validator.clone(),
                        size: file.size,
                    },
                );
                self.write_manifest(&manifest)?;
            }
            match self.drain_one(file, &mut written, max).await {
                Ok(()) => {}
                Err(DrainFailure::Refused(err)) => {
                    self.discard(&mut manifest, &file.key);
                    return Err(err);
                }
                Err(DrainFailure::Kept(err)) => return Err(err),
            }
        }
        Ok(())
    }

    /// Writes one file's body from its start offset to its end.
    ///
    /// # Arguments
    ///
    /// * `file` - The file; its body is taken.
    /// * `written` - Bytes this attempt has written so far, across files;
    ///   grows with every chunk.
    /// * `max` - Most bytes `written` may reach, when bounded.
    async fn drain_one(
        &self,
        file: &mut FetchedStream,
        written: &mut u64,
        max: Option<u64>,
    ) -> std::result::Result<(), DrainFailure> {
        let path = self.path_of(&file.key);
        let mut out = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|err| DrainFailure::Kept(io_failure(&file.key, &err)))?;
        // Drops whatever lies past the offset the body starts at (all of it
        // when the guest starts the file over), then writes from there.
        out.set_len(file.start_offset)
            .and_then(|()| out.seek(SeekFrom::Start(file.start_offset)).map(drop))
            .map_err(|err| DrainFailure::Kept(io_failure(&file.key, &err)))?;
        let body = std::mem::take(&mut file.body);
        let mut reader = body.open().await.map_err(DrainFailure::Kept)?;
        let mut position = file.start_offset;
        let mut buf = vec![0u8; CHUNK_BYTES];
        loop {
            self.check_cancel().map_err(DrainFailure::Kept)?;
            let read = reader.read(&mut buf).await.map_err(|err| {
                DrainFailure::Kept(PluginError::unavailable(format!(
                    "fetched file {} failed mid-stream: {err}",
                    file.key
                )))
            })?;
            if read == 0 {
                break;
            }
            let chunk = &buf[..read];
            let len = u64::try_from(read).unwrap_or(u64::MAX);
            position = position.saturating_add(len);
            if file.size.is_some_and(|size| position > size) {
                return Err(DrainFailure::Refused(PluginError::invalid_params(format!(
                    "fetched file {} is longer than its declared size",
                    file.key
                ))));
            }
            *written = written.saturating_add(len);
            if let Some(max) = max {
                if *written > max {
                    return Err(DrainFailure::Kept(over_budget(max, *written)));
                }
            }
            out.write_all(chunk)
                .map_err(|err| DrainFailure::Kept(io_failure(&file.key, &err)))?;
        }
        out.flush()
            .map_err(|err| DrainFailure::Kept(io_failure(&file.key, &err)))?;
        if let Some(size) = file.size {
            if position < size {
                return Err(DrainFailure::Kept(PluginError::unavailable(format!(
                    "fetched file {} ended at byte {position} of {size}",
                    file.key
                ))));
            }
        }
        Ok(())
    }

    /// Fails when the acquire was cancelled.
    fn check_cancel(&self) -> std::result::Result<(), PluginError> {
        if self
            .cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::SeqCst))
        {
            return Err(PluginError::cancelled("the acquire was cancelled"));
        }
        Ok(())
    }

    /// Forgets the held file `key` (its bytes and its manifest entry), so
    /// the next attempt starts it over.
    fn discard(&self, manifest: &mut Manifest, key: &str) {
        if let Err(err) = std::fs::remove_file(self.path_of(key)) {
            if err.kind() != std::io::ErrorKind::NotFound {
                tracing::debug!(key, error = %err, "could not discard a fetched file");
            }
        }
        if self.resumable && manifest.files.remove(key).is_some() {
            let _ = self.write_manifest(manifest);
        }
    }

    /// The resume folder's manifest; empty when it is missing or unreadable.
    fn read_manifest(&self) -> Manifest {
        std::fs::read(self.dir.join(MANIFEST))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Replaces the resume folder's manifest with `manifest`.
    ///
    /// # Errors
    ///
    /// Returns `internal` when it cannot be written.
    fn write_manifest(&self, manifest: &Manifest) -> std::result::Result<(), PluginError> {
        let bytes = serde_json::to_vec(manifest)
            .map_err(|err| PluginError::internal(format!("fetch manifest: {err}")))?;
        let staged = self.dir.join(format!("{MANIFEST}.tmp"));
        std::fs::write(&staged, bytes)
            .and_then(|()| std::fs::rename(&staged, self.dir.join(MANIFEST)))
            .map_err(|err| PluginError::internal(format!("fetch manifest: {err}")))
    }
}

/// Why one file's drain stopped.
#[derive(Debug)]
enum DrainFailure {
    /// The guest broke the reply's rules for this file; its held bytes
    /// cannot be trusted and go.
    Refused(PluginError),
    /// The drain stopped for another reason; what arrived stays for the next
    /// attempt.
    Kept(PluginError),
}

/// Checks where a body starts against what the host offered.
///
/// A body may start at 0 (the guest starts the file over) or at exactly the
/// offset the host offered for that key. Resuming at a nonzero offset also
/// needs the file to be the same one: its validator must match the held
/// one, or, when the earlier attempt had no validator, its size must.
///
/// # Arguments
///
/// * `file` - The guest's stream.
/// * `offered` - The resume entry the host sent for this key, if any.
/// * `held` - What the manifest says about the held file, if anything.
///
/// # Errors
///
/// Returns `invalid_params` naming the key when the start is refused.
fn check_start(
    file: &FetchedStream,
    offered: Option<&FetchResume>,
    held: Option<&Held>,
) -> std::result::Result<(), PluginError> {
    if file.start_offset == 0 {
        return Ok(());
    }
    let refused = |why: &str| {
        PluginError::invalid_params(format!(
            "fetched file {} starts at byte {}: {why}",
            file.key, file.start_offset
        ))
    };
    let Some(offered) = offered else {
        return Err(refused("the host offered no resume for it"));
    };
    if offered.offset != file.start_offset {
        return Err(refused("the host offered a different offset"));
    }
    let Some(held) = held else {
        return Err(refused("the host holds no record of the earlier file"));
    };
    let same = match (&held.validator, &file.validator) {
        (Some(was), now) => now.as_ref() == Some(was),
        (None, _) => held.size.is_some() && held.size == file.size,
    };
    if !same {
        return Err(refused("the file changed since the earlier attempt"));
    }
    Ok(())
}

/// The budget error for `used` bytes against `max`.
fn over_budget(max: u64, used: u64) -> PluginError {
    PluginError::limit_exceeded(LimitExceeded::new("acquire scratch", max, used))
}

/// The error of a local write to the file with `key`.
fn io_failure(key: &str, err: &std::io::Error) -> PluginError {
    PluginError::internal(format!("cannot write fetched file {key}: {err}"))
}

#[cfg(test)]
#[path = "fetch_drain_tests.rs"]
mod tests;
