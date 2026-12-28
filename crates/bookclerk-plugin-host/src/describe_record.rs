//! What a plugin answered to `describe`, kept across host restarts.
//!
//! A plugin that may sleep is registered behind an on-demand proxy, which
//! answers from what the guest described and starts the guest on its first
//! real call. Without a record of that answer the host had to start every
//! such guest once at each launch, one after another, only to ask it who it
//! is; on a quarter of a CPU that was about a second per plugin before the
//! server listened. A [`DescribeRecord`] keeps the answer in the host's
//! cache, so a later launch registers the plugin asleep.
//!
//! A record counts only while everything the answer can depend on is as it
//! was: the installed files, the host build, the instance's configuration
//! revision and the approved grant ([`DescribeRecord::plan`]). Anything else
//! is a miss, and the plugin is started and health-checked as before. A
//! start that fails later drops the record ([`DescribeRecord::forget`]), so
//! the next launch starts the plugin and reports its health again.
//!
//! The file holds no secret and no guest can reach it: guests never get the
//! cache root. Losing it costs one plugin start.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use bookclerk_config::Config;
use bookclerk_plugin_abi::PluginDescribe;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::{DiscoveredPlugin, PluginGrant};

/// Directory under the host's cache that holds the records.
const RECORD_DIR: &str = "plugin-describe";

/// Layout of the record file and of its stamp; a change makes every stored
/// record a miss.
const RECORD_FORMAT: u32 = 1;

/// The most files an install may hold to be stamped. A larger one is not
/// recorded and starts at every launch.
const MAX_STAMPED_FILES: usize = 20_000;

/// The largest record file the host reads back, in bytes.
const MAX_RECORD_BYTES: u64 = 1024 * 1024;

/// The stored form of one record.
#[derive(Serialize, Deserialize)]
struct Stored {
    /// Digest of everything the answer depends on.
    stamp: String,
    /// The guest's answer, as the host accepted it.
    describe: PluginDescribe,
}

/// Where one instance's record lives, and the stamp it must carry now.
#[derive(Debug, Clone)]
pub(crate) struct DescribeRecord {
    /// The record file.
    path: PathBuf,
    /// Digest of the install, host build, configuration and grant.
    stamp: String,
    /// Whether an answer given now may be kept ([`settled`]).
    settled: bool,
}

impl DescribeRecord {
    /// Works out the record of one deployed instance.
    ///
    /// # Arguments
    ///
    /// * `plugin` - the installed plugin the deployment spawns.
    /// * `config` - host config; names the cache directory.
    /// * `plugin_instance_id` - the deployed instance.
    /// * `config_revision` - revision of the instance document it applies.
    ///
    /// # Returns
    ///
    /// The record and the approved grant it was stamped with; `None` when
    /// the plugin has no covering grant or its files cannot be stamped, so
    /// the ordinary start runs and reports what is wrong.
    pub(crate) async fn plan(
        plugin: &DiscoveredPlugin,
        config: &Config,
        plugin_instance_id: &str,
        config_revision: i64,
    ) -> Option<(Self, PluginGrant)> {
        let plugin = plugin.clone();
        let paths = config.paths().clone();
        let instance = plugin_instance_id.to_string();
        bookclerk_config::task::spawn_blocking(move || {
            let grant = crate::consent::spawn_grant(&paths.files_dir, &plugin).ok()?;
            let mut hasher = Sha256::new();
            hasher.update(RECORD_FORMAT.to_le_bytes());
            hash_text(&mut hasher, env!("CARGO_PKG_VERSION"));
            hash_host(&mut hasher).ok()?;
            hash_text(&mut hasher, plugin.plugin_key().canonical());
            hash_text(&mut hasher, &instance);
            hash_text(&mut hasher, &format!("{:?}", plugin.state_scope));
            hasher.update(config_revision.to_le_bytes());
            hash_text(&mut hasher, &crate::grant_revision(&grant));
            let newest = hash_install(&mut hasher, &plugin.root).ok()??;
            let name = hex::encode(&Sha256::digest(instance.as_bytes())[..16]);
            Some((
                Self {
                    path: paths.cache_dir.join(RECORD_DIR).join(name + ".json"),
                    stamp: hex::encode(hasher.finalize()),
                    settled: settled(newest, SystemTime::now()),
                },
                grant,
            ))
        })
        .await
        .ok()
        .flatten()
    }

    /// The recorded answer, when it was given under the same stamp.
    ///
    /// # Returns
    ///
    /// `None` when there is no record, it is stale, or it cannot be read.
    pub(crate) async fn read(&self) -> Option<PluginDescribe> {
        let record = self.clone();
        bookclerk_config::task::spawn_blocking(move || record.read_now())
            .await
            .ok()
            .flatten()
    }

    /// Stores what a healthy guest answered; an unchanged answer writes
    /// nothing, and neither does one of an install that is not [`settled`].
    /// A failed write is logged: the next launch starts the plugin.
    pub(crate) async fn keep(&self, describe: &PluginDescribe) {
        if !self.settled {
            return;
        }
        let record = self.clone();
        let describe = describe.clone();
        let _ = bookclerk_config::task::spawn_blocking(move || {
            if record.read_now().as_ref() == Some(&describe) {
                return;
            }
            if let Err(err) = record.write_now(describe) {
                tracing::debug!(
                    record = %record.path.display(),
                    error = %err,
                    "could not keep a plugin's describe record"
                );
            }
        })
        .await;
    }

    /// Drops the record, so the next launch starts the plugin and checks its
    /// health.
    pub(crate) async fn forget(&self) {
        let path = self.path.clone();
        let _ = bookclerk_config::task::spawn_blocking(move || std::fs::remove_file(path)).await;
    }

    /// [`Self::read`] on the calling thread.
    fn read_now(&self) -> Option<PluginDescribe> {
        let meta = std::fs::symlink_metadata(&self.path).ok()?;
        if !meta.file_type().is_file() || meta.len() > MAX_RECORD_BYTES {
            return None;
        }
        let stored: Stored = serde_json::from_slice(&std::fs::read(&self.path).ok()?).ok()?;
        (stored.stamp == self.stamp).then_some(stored.describe)
    }

    /// Writes the record beside its final name and renames it into place,
    /// so a reader never sees half of one.
    ///
    /// # Errors
    ///
    /// Returns the I/O or serialization error.
    fn write_now(&self, describe: PluginDescribe) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(&Stored {
            stamp: self.stamp.clone(),
            describe,
        })?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let staged = self
            .path
            .with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
        let written =
            std::fs::write(&staged, bytes).and_then(|()| std::fs::rename(&staged, &self.path));
        if written.is_err() {
            let _ = std::fs::remove_file(&staged);
        }
        written
    }
}

/// Hashes `text` with its length, so two adjacent values cannot run
/// together.
fn hash_text(hasher: &mut Sha256, text: &str) {
    hasher.update(u64::try_from(text.len()).unwrap_or(u64::MAX).to_le_bytes());
    hasher.update(text.as_bytes());
}

/// Hashes a file's size and its modification time in whole seconds, which is
/// all an unpacked archive or container layer keeps.
///
/// # Returns
///
/// That modification time, in seconds since the Unix epoch; 0 when the file
/// system does not say.
fn hash_facts(hasher: &mut Sha256, meta: &std::fs::Metadata) -> u64 {
    hasher.update(meta.len().to_le_bytes());
    let modified = meta.modified().map_or(0, unix_seconds);
    hasher.update(modified.to_le_bytes());
    modified
}

/// `at` in whole seconds since the Unix epoch; 0 for an earlier time.
fn unix_seconds(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Whether an install whose newest file changed in second `newest` can no
/// longer change unseen at `now`: another write in that same second could
/// leave size and time as they were, so its answer is not kept until a later
/// launch.
fn settled(newest: u64, now: SystemTime) -> bool {
    newest < unix_seconds(now)
}

/// Hashes the running host binary's facts, so a rebuilt or upgraded host
/// asks every plugin again.
///
/// # Errors
///
/// Returns the I/O error when the binary cannot be looked at.
fn hash_host(hasher: &mut Sha256) -> std::io::Result<()> {
    hash_facts(hasher, &std::fs::metadata(std::env::current_exe()?)?);
    Ok(())
}

/// Hashes where the install is, the manifest's text and, for every file of
/// the install, its relative path, size and modification time. A version
/// from the library lies in a folder named after its digest, so the folder
/// tells two builds apart whose archives give every file one time. Contents
/// are not read: the record decides only what a sleeping plugin says about
/// itself, and the checks that guard running it are made at every start.
///
/// # Returns
///
/// The second in which its newest file changed; `None` when the install
/// holds more than [`MAX_STAMPED_FILES`] entries.
///
/// # Errors
///
/// Returns the I/O error when the install cannot be walked.
fn hash_install(hasher: &mut Sha256, root: &Path) -> std::io::Result<Option<u64>> {
    hash_text(hasher, &root.to_string_lossy());
    hash_text(hasher, &std::fs::read_to_string(root.join("plugin.toml"))?);
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                pending.push(entry.path());
            } else {
                // Of a link itself, not of what it names.
                files.push((entry.path(), entry.metadata()?));
            }
            if files.len() + pending.len() > MAX_STAMPED_FILES {
                return Ok(None);
            }
        }
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    let mut newest = 0;
    for (path, meta) in &files {
        let relative = path.strip_prefix(root).unwrap_or(path);
        hash_text(hasher, &relative.to_string_lossy());
        newest = newest.max(hash_facts(hasher, meta));
    }
    Ok(Some(newest))
}

#[cfg(test)]
#[path = "describe_record_tests.rs"]
mod tests;
