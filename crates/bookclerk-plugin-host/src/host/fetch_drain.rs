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
    check_resume_start, extension_for, looks_like_pdf, sniff_extension, valid_fetch_key,
    BodyLength, BodyStart, FetchResume, FetchedFileRole, FetchedStream, HeldFile, LengthBroken,
    LimitExceeded, PluginError, PluginErrorCode, FETCHED_EXTENSIONS, PDF_HEAD_BYTES,
    SNIFF_HEAD_BYTES,
};
use bookclerk_source::{FetchOptions, ScratchBudget, ScratchDenied};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

/// Name of the manifest kept beside the files in a resume folder. Files are
/// named `<key>` or `<key>.<ext>` with keys of `[a-z0-9-]` only, never
/// empty, so no file can be named like it (a leading dot).
const MANIFEST: &str = bookclerk_source::RESUME_MANIFEST;

/// Name of the folder under `cache_dir` a fetch without a resume folder
/// drains into.
const FETCHED: &str = "fetched";

/// Largest read from a body before the cancel flag and the budget are
/// checked again, in bytes.
const CHUNK_BYTES: usize = 1024 * 1024;

/// Longest a companion PDF may take, from opening its body to its last byte.
/// The audio is complete by then and waits for it, so a store that stops
/// sending must not hold the title. At this length a 60 MiB scan still
/// arrives over a 1 Mbit/s line.
const PDF_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// A companion PDF in the folder that audio may push out.
struct SparePdf {
    /// The PDF's key.
    key: String,
    /// Bytes of it an earlier attempt left.
    resumed: u64,
    /// Bytes of it in the folder now.
    bytes: u64,
}

/// What one drain has counted so far.
struct Tally {
    /// Bytes the folder holds across files, grown by what arrives.
    written: u64,
    /// The part of `written` that earlier attempts left; the rest is what
    /// this one received.
    resumed: u64,
    /// The companion PDF, while the folder holds bytes of it.
    spare_pdf: Option<SparePdf>,
    /// Why the companion PDF is not kept; it is not drained once set.
    pdf_failure: Option<PluginError>,
}

/// What the host knows about one held file from the attempt that wrote it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Held {
    /// The guest's `validator` for the file then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    validator: Option<String>,
    /// The guest's declared total `size` of the file then, in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    /// The extension the host named the file with, from [`extension_for`]
    /// or [`sniff_extension`]; `None` when the file has none yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ext: Option<String>,
}

impl Held {
    /// The held file's extension, when it is one the host gives out (a
    /// manifest edited by hand cannot name another file).
    fn ext(&self) -> Option<&'static str> {
        self.ext.as_deref().and_then(known_extension)
    }
}

/// The resume folder's manifest: what each held file is, by key.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Manifest {
    /// Held files by key.
    #[serde(default)]
    files: BTreeMap<String, Held>,
}

/// What one finished drain brought in.
#[derive(Debug)]
pub(crate) struct Drained {
    /// Each file's final path, by key.
    pub(crate) paths: BTreeMap<String, PathBuf>,
    /// Bytes that arrived in this drain, across files; the bytes a resumed
    /// file already held are not counted.
    pub(crate) received: u64,
    /// The download's format, from
    /// [`download_format`](super::store_download::download_format).
    pub(crate) format: &'static str,
    /// Why the reply's `companionPdf` has no path, when its drain failed:
    /// the other files are whole either way.
    pub(crate) pdf_failure: Option<PluginError>,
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
    /// What bounds the bytes the folder holds at once, when bounded: the
    /// files an earlier attempt left plus what this one writes.
    budget: Option<Arc<dyn ScratchBudget>>,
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
            budget: opts.budget.clone(),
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
        let mut manifest = self.read_manifest();
        self.reconcile_renames(&mut manifest);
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
            let Ok(meta) = std::fs::symlink_metadata(self.path_of(&key, held.ext())) else {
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

    /// Records the extension of a file an earlier attempt renamed to the
    /// format its first bytes show but stopped before writing that to the
    /// manifest, so the file is resumed or removed under its real name and
    /// never left behind, still counted, under a name the manifest lacks.
    ///
    /// # Arguments
    ///
    /// * `manifest` - The manifest as read; entries without an extension
    ///   whose bare file is missing take the first extension a file has.
    fn reconcile_renames(&self, manifest: &mut Manifest) {
        for (key, held) in &mut manifest.files {
            if held.ext.is_some() || !valid_fetch_key(key) || self.path_of(key, None).exists() {
                continue;
            }
            held.ext = FETCHED_EXTENSIONS
                .iter()
                .find(|ext| self.path_of(key, Some(ext)).is_file())
                .map(|ext| (*ext).to_string());
        }
    }

    /// Where the file with `key` is written.
    ///
    /// # Arguments
    ///
    /// * `key` - A key [`bookclerk_plugin_abi::validate_plain_fetch`] has
    ///   accepted.
    /// * `ext` - The file's extension, when the host has named its format.
    ///
    /// # Returns
    ///
    /// The file's path in the drain folder: `<key>` or `<key>.<ext>`. Keys
    /// hold no `.`, so no two keys share a name.
    pub(crate) fn path_of(&self, key: &str, ext: Option<&str>) -> PathBuf {
        match ext {
            Some(ext) => self.dir.join(format!("{key}.{ext}")),
            None => self.dir.join(key),
        }
    }

    /// Where the entries of the `archive` file with `key` are expanded:
    /// `<key>.unpacked`, a folder no file key or extension can name.
    ///
    /// # Arguments
    ///
    /// * `key` - An accepted key.
    pub(crate) fn unpack_dir(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.unpacked"))
    }

    /// Reserves room for `bytes` beside the drained files, or as much of it
    /// as the budget has left.
    ///
    /// # Arguments
    ///
    /// * `bytes` - Most bytes everything expanded from archives may take
    ///   together.
    ///
    /// # Returns
    ///
    /// Bytes the expansions may take together, or `None` when the folder is
    /// not bounded.
    ///
    /// # Errors
    ///
    /// Returns `unavailable` when the budget cannot be checked.
    pub(crate) async fn room_beside(
        &self,
        bytes: u64,
    ) -> std::result::Result<Option<u64>, PluginError> {
        match &self.budget {
            Some(budget) => {
                let held = self.held_bytes();
                let total = budget
                    .cover_up_to(held.saturating_add(bytes))
                    .await
                    .map_err(denied)?;
                Ok(Some(total.saturating_sub(held)))
            }
            None => Ok(None),
        }
    }

    /// [`Self::room_beside`] for the audio of a reply that also brought a
    /// companion PDF: once the audio has used up all the room there is beside
    /// the PDF, the PDF is removed and its room given to the audio.
    ///
    /// # Arguments
    ///
    /// * `bytes` - As in [`Self::room_beside`]; a guess, so less room than
    ///   this may still be enough.
    /// * `spent` - The room the expansions ran out of, when they did.
    /// * `pdf` - The drained PDF's key, taken when the PDF is removed.
    ///
    /// # Errors
    ///
    /// As [`Self::room_beside`].
    pub(crate) async fn room_before_pdf(
        &self,
        bytes: u64,
        spent: Option<u64>,
        pdf: &std::sync::Mutex<Option<String>>,
    ) -> std::result::Result<Option<u64>, PluginError> {
        let room = self.room_beside(bytes).await?;
        let used_up = room
            .zip(spent)
            .is_some_and(|(room, spent)| room < bytes && room <= spent);
        if !used_up {
            return Ok(room);
        }
        let key = pdf
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(key) = key else {
            return Ok(room);
        };
        tracing::warn!("scratch is short; dropping the companion PDF to expand the audio");
        self.discard_pdf(&mut self.read_manifest(), &key)?;
        self.room_beside(bytes).await
    }

    /// Makes sure the folder may hold `bytes` in total before they land.
    ///
    /// # Errors
    ///
    /// Returns `limit_exceeded` past the budget, or `unavailable` when it
    /// cannot be checked.
    async fn cover(&self, bytes: u64) -> std::result::Result<(), PluginError> {
        match &self.budget {
            Some(budget) => budget.cover(bytes).await.map_err(denied),
            None => Ok(()),
        }
    }

    /// [`Self::cover`] for `incoming` more bytes of a file with `role`. When
    /// they do not fit beside a companion PDF the folder holds (an earlier
    /// attempt's, say), any other file takes its room: the PDF is removed,
    /// and reported as failed.
    ///
    /// # Errors
    ///
    /// As [`Self::cover`], or `internal` when the PDF cannot be removed.
    async fn cover_file(
        &self,
        role: FetchedFileRole,
        incoming: u64,
        manifest: &mut Manifest,
        tally: &mut Tally,
    ) -> std::result::Result<(), PluginError> {
        let covered = self.cover(tally.written.saturating_add(incoming)).await;
        match covered {
            Err(err)
                if role != FetchedFileRole::CompanionPdf
                    && err.code == PluginErrorCode::LimitExceeded =>
            {
                let Some(pdf) = tally.spare_pdf.take() else {
                    return Err(err);
                };
                tracing::warn!("scratch is short; dropping the companion PDF to fetch the audio");
                self.discard_pdf(manifest, &pdf.key)?;
                tally.written = tally.written.saturating_sub(pdf.bytes);
                tally.resumed = tally.resumed.saturating_sub(pdf.resumed);
                tally.pdf_failure = Some(PluginError::unavailable(
                    "it was dropped to make room for the audio",
                ));
                self.cover(tally.written.saturating_add(incoming)).await
            }
            covered => covered,
        }
    }

    /// Pulls every file's body into the folder, one at a time, in list
    /// order.
    ///
    /// A `companionPdf` that fails, takes longer than [`PDF_DEADLINE`], does
    /// not fit the budget beside the other files or is no PDF is removed and
    /// reported in [`Drained::pdf_failure`]; the other files
    /// still drain. Only a cancelled acquire stops there.
    ///
    /// # Arguments
    ///
    /// * `files` - The validated reply's files; each body is taken.
    /// * `resume` - The entries [`Self::prepare`] returned and the guest was
    ///   sent.
    ///
    /// # Returns
    ///
    /// Where each file is, how many bytes arrived and in which format.
    ///
    /// # Errors
    ///
    /// * `cancelled` when the acquire's cancel flag is set; one set before
    ///   the drain starts leaves every held file as it was.
    /// * `internal` when a held file the reply drops or starts over cannot
    ///   be removed.
    /// * `limit_exceeded` when the folder would hold more than the budget
    ///   (held files plus new bytes), judged from a declared size before the
    ///   body is opened, or from the bytes that arrive.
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
    ) -> std::result::Result<Drained, PluginError> {
        let mut paths = BTreeMap::new();
        let mut manifest = if self.resumable {
            self.read_manifest()
        } else {
            Manifest::default()
        };
        // A cancelled acquire changes nothing on disk: what is held stays
        // for the next attempt.
        self.check_cancel()?;
        // Every start is checked before anything is removed or counted, so
        // a refused reply only drops the file it got wrong.
        for file in files.iter() {
            let offered = resume.iter().find(|entry| entry.key == file.key);
            if let Err(err) = check_start(file, offered, manifest.files.get(&file.key)) {
                let _ = self.discard(&mut manifest, &file.key);
                return Err(err);
            }
        }
        // Files an earlier attempt held that this reply no longer lists
        // (the guest now sends another set, say a `whole` file instead of
        // parts) are never resumed, and files the guest starts over keep
        // nothing: both are removed before the budget counts what the
        // folder holds. A started-over file is removed before the manifest
        // records what the guest sends now, so no new validator ever sits
        // beside old bytes, and its new bytes go to a new file, never
        // through a link the old one may have to a stored copy.
        let dropped: Vec<String> = manifest
            .files
            .keys()
            .filter(|key| {
                files
                    .iter()
                    .find(|file| &file.key == *key)
                    .is_none_or(|file| file.start_offset == 0)
            })
            .cloned()
            .collect();
        for key in dropped {
            self.discard(&mut manifest, &key)?;
        }
        // Archive expansions are redone from the archive after every drain,
        // so an earlier attempt's (including one for an archive this reply
        // dropped) is removed before the budget counts the folder.
        self.clear_expansions()?;
        // The budget covers what the folder holds (the files being resumed)
        // plus what arrives.
        let held = self.held_bytes();
        let mut tally = Tally {
            written: held,
            resumed: held,
            spare_pdf: files
                .iter()
                .find(|file| file.role == FetchedFileRole::CompanionPdf && file.start_offset > 0)
                .map(|file| SparePdf {
                    key: file.key.clone(),
                    resumed: file.start_offset,
                    bytes: file.start_offset,
                }),
            pdf_failure: None,
        };
        for file in files.iter_mut() {
            self.check_cancel()?;
            if file.role != FetchedFileRole::CompanionPdf {
                let path = self.drain_file(file, &mut manifest, &mut tally).await?;
                paths.insert(file.key.clone(), path);
                continue;
            }
            if tally.pdf_failure.is_some() {
                continue;
            }
            let before = tally.written;
            let drained = tokio::time::timeout(
                PDF_DEADLINE,
                self.drain_file(file, &mut manifest, &mut tally),
            )
            .await
            .unwrap_or_else(|_| {
                Err(PluginError::unavailable(format!(
                    "fetched file {} took longer than {} minutes",
                    file.key,
                    PDF_DEADLINE.as_secs() / 60
                )))
            });
            match drained {
                Ok(path) => {
                    paths.insert(file.key.clone(), path);
                    tally.spare_pdf = Some(SparePdf {
                        key: file.key.clone(),
                        resumed: file.start_offset,
                        bytes: tally
                            .written
                            .saturating_sub(before)
                            .saturating_add(file.start_offset),
                    });
                }
                Err(err) => {
                    self.check_cancel()?;
                    self.discard_pdf(&mut manifest, &file.key)?;
                    // Its new bytes and the ones it resumed are gone.
                    tally.written = before.saturating_sub(file.start_offset);
                    tally.resumed = tally.resumed.saturating_sub(file.start_offset);
                    tally.spare_pdf = None;
                    tally.pdf_failure = Some(err);
                }
            }
        }
        if tally.pdf_failure.is_some() {
            // One that had arrived can still have made room for audio.
            for file in files.iter() {
                if file.role == FetchedFileRole::CompanionPdf {
                    paths.remove(&file.key);
                }
            }
        }
        let format = super::store_download::download_format(files.iter().map(|file| {
            let ext = paths
                .get(&file.key)
                .and_then(|path| path.extension())
                .and_then(|ext| ext.to_str())
                .and_then(known_extension);
            (file.role, ext)
        }));
        Ok(Drained {
            paths,
            received: tally.written.saturating_sub(tally.resumed),
            format,
            pdf_failure: tally.pdf_failure,
        })
    }

    /// Reserves room for one file, records it in the manifest, pulls its
    /// body and names it.
    ///
    /// # Arguments
    ///
    /// * `file` - The file; its body is taken.
    /// * `manifest` - The resume folder's manifest, updated for the file.
    /// * `tally` - What the drain has counted so far, grown by what arrives.
    ///
    /// # Returns
    ///
    /// The file's final path.
    ///
    /// # Errors
    ///
    /// As [`Self::drain`]; a refused file's held bytes are discarded, and
    /// what arrived of any other failed one stays.
    async fn drain_file(
        &self,
        file: &mut FetchedStream,
        manifest: &mut Manifest,
        tally: &mut Tally,
    ) -> std::result::Result<PathBuf, PluginError> {
        // A resumed file keeps the name it was given; a started-over
        // one is named from what the guest says it is now.
        let ext = if file.start_offset > 0 {
            manifest.files.get(&file.key).and_then(Held::ext)
        } else {
            extension_for(file.content_type.as_deref(), file.role)
        };
        // A declared size is reserved whole before the body is opened,
        // so two fetches that cannot both fit do not both start.
        if let Some(size) = file.size {
            let incoming = size.saturating_sub(file.start_offset);
            self.cover_file(file.role, incoming, manifest, tally)
                .await?;
        }
        if self.resumable {
            manifest.files.insert(
                file.key.clone(),
                Held {
                    validator: file.validator.clone(),
                    size: file.size,
                    ext: ext.map(str::to_string),
                },
            );
            self.write_manifest(manifest)?;
        }
        match self.drain_one(file, ext, manifest, tally).await {
            Ok(()) => {
                let path = self.name_sniffed(manifest, &file.key, file.role, ext)?;
                if file.role == FetchedFileRole::CompanionPdf {
                    check_pdf(&file.key, &path)?;
                }
                Ok(path)
            }
            Err(DrainFailure::Refused(err)) => {
                let _ = self.discard(manifest, &file.key);
                Err(err)
            }
            Err(DrainFailure::Kept(err)) => Err(err),
        }
    }

    /// Removes a companion PDF whose drain failed, bytes and manifest entry,
    /// so it takes no room beside the files that arrived.
    ///
    /// # Arguments
    ///
    /// * `manifest` - The resume folder's manifest.
    /// * `key` - The PDF's key.
    ///
    /// # Errors
    ///
    /// Returns `internal` when the file exists and cannot be removed.
    fn discard_pdf(
        &self,
        manifest: &mut Manifest,
        key: &str,
    ) -> std::result::Result<(), PluginError> {
        self.discard(manifest, key)?;
        // Without a resume folder the manifest names nothing, so the file
        // goes under the name its role gives it.
        let named = self.path_of(key, extension_for(None, FetchedFileRole::CompanionPdf));
        match std::fs::remove_file(named) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(io_failure(key, &err)),
            Ok(()) | Err(_) => Ok(()),
        }
    }

    /// The final path of a fully drained file: as named, or, when no
    /// content type named its format, renamed to the extension its first
    /// bytes show (left as it is when they show none). Sniffed MP4 audio
    /// is an `.m4b` as the whole edition, as [`extension_for`] names it.
    ///
    /// # Errors
    ///
    /// Returns `internal` when the file cannot be read or renamed.
    fn name_sniffed(
        &self,
        manifest: &mut Manifest,
        key: &str,
        role: FetchedFileRole,
        ext: Option<&'static str>,
    ) -> std::result::Result<PathBuf, PluginError> {
        let path = self.path_of(key, ext);
        if ext.is_some() {
            return Ok(path);
        }
        let mut head = [0u8; SNIFF_HEAD_BYTES];
        let read = std::fs::File::open(&path)
            .and_then(|mut f| std::io::Read::read(&mut f, &mut head))
            .map_err(|err| io_failure(key, &err))?;
        let Some(sniffed) = sniff_extension(&head[..read], role) else {
            return Ok(path);
        };
        let named = self.path_of(key, Some(sniffed));
        std::fs::rename(&path, &named).map_err(|err| io_failure(key, &err))?;
        if let Some(held) = manifest.files.get_mut(key) {
            held.ext = Some(sniffed.to_string());
            self.write_manifest(manifest)?;
        }
        Ok(named)
    }

    /// Writes one file's body from its start offset to its end.
    ///
    /// # Arguments
    ///
    /// * `file` - The file; its body is taken.
    /// * `ext` - The extension the file is named with.
    /// * `manifest` - The resume folder's manifest.
    /// * `tally` - What the drain has counted so far; grows with every
    ///   chunk, each covered by the budget before it is written.
    async fn drain_one(
        &self,
        file: &mut FetchedStream,
        ext: Option<&str>,
        manifest: &mut Manifest,
        tally: &mut Tally,
    ) -> std::result::Result<(), DrainFailure> {
        let path = self.path_of(&file.key, ext);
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
        let mut length = BodyLength::new(file.start_offset, file.size);
        let mut buf = vec![0u8; CHUNK_BYTES];
        loop {
            self.check_cancel().map_err(DrainFailure::Kept)?;
            let read = reader
                .read(&mut buf)
                .await
                .map_err(|err| DrainFailure::Kept(read_failure(&file.key, err)))?;
            if read == 0 {
                break;
            }
            let chunk = &buf[..read];
            let len = u64::try_from(read).unwrap_or(u64::MAX);
            if length.push(len).is_err() {
                return Err(DrainFailure::Refused(PluginError::invalid_params(format!(
                    "fetched file {} is longer than its declared size",
                    file.key
                ))));
            }
            self.cover_file(file.role, len, manifest, tally)
                .await
                .map_err(DrainFailure::Kept)?;
            tally.written = tally.written.saturating_add(len);
            out.write_all(chunk)
                .map_err(|err| DrainFailure::Kept(io_failure(&file.key, &err)))?;
        }
        out.flush()
            .map_err(|err| DrainFailure::Kept(io_failure(&file.key, &err)))?;
        match length.finish() {
            Err(LengthBroken::Short { at, size }) => {
                Err(DrainFailure::Kept(PluginError::unavailable(format!(
                    "fetched file {} ended at byte {at} of {size}",
                    file.key
                ))))
            }
            Err(LengthBroken::Overrun { .. }) | Ok(()) => Ok(()),
        }
    }

    /// Bytes the files in the folder take together (the manifest left
    /// out).
    fn held_bytes(&self) -> u64 {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return 0;
        };
        entries
            .flatten()
            .filter(|entry| !entry.file_name().to_string_lossy().starts_with(MANIFEST))
            .filter_map(|entry| entry.metadata().ok())
            .filter(std::fs::Metadata::is_file)
            .fold(0u64, |total, meta| total.saturating_add(meta.len()))
    }

    /// Removes every `<key>.unpacked` folder an earlier attempt expanded.
    ///
    /// # Errors
    ///
    /// Returns `internal` when the folder cannot be listed or an expansion
    /// cannot be removed.
    fn clear_expansions(&self) -> std::result::Result<(), PluginError> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => {
                return Err(PluginError::internal(format!(
                    "list the fetch folder: {err}"
                )))
            }
        };
        for entry in entries.flatten() {
            let is_expansion = entry.file_name().to_string_lossy().ends_with(".unpacked")
                && entry.file_type().is_ok_and(|kind| kind.is_dir());
            if is_expansion {
                std::fs::remove_dir_all(entry.path()).map_err(|err| {
                    PluginError::internal(format!("remove an earlier expansion: {err}"))
                })?;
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
    /// the next attempt starts it over. The manifest entry goes only once
    /// the file is gone (or was never there).
    ///
    /// # Errors
    ///
    /// Returns `internal` when the file exists and cannot be removed, or the
    /// manifest cannot be written.
    fn discard(&self, manifest: &mut Manifest, key: &str) -> std::result::Result<(), PluginError> {
        let ext = manifest.files.get(key).and_then(Held::ext);
        match std::fs::remove_file(self.path_of(key, ext)) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(io_failure(key, &err)),
        }
        if self.resumable && manifest.files.remove(key).is_some() {
            self.write_manifest(manifest)?;
        }
        Ok(())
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

/// Checks that a drained companion PDF starts like one, so a store's error
/// page is never kept as the title's PDF.
///
/// # Arguments
///
/// * `key` - The file's key.
/// * `path` - The drained file.
///
/// # Errors
///
/// Returns `invalid_params` when it is no PDF, or `internal` when it cannot
/// be read.
fn check_pdf(key: &str, path: &std::path::Path) -> std::result::Result<(), PluginError> {
    let mut head = Vec::with_capacity(PDF_HEAD_BYTES);
    let limit = u64::try_from(PDF_HEAD_BYTES).unwrap_or(u64::MAX);
    std::fs::File::open(path)
        .and_then(|file| {
            std::io::Read::read_to_end(&mut std::io::Read::take(file, limit), &mut head)
        })
        .map_err(|err| io_failure(key, &err))?;
    if looks_like_pdf(&head) {
        Ok(())
    } else {
        Err(PluginError::invalid_params(format!(
            "fetched file {key} is not a PDF"
        )))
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

/// Checks where a body starts against what the host offered, with
/// [`check_resume_start`] (the rules the `fetch_resume` fuzz target checks).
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
    let body = BodyStart {
        start_offset: file.start_offset,
        validator: file.validator.as_deref(),
        size: file.size,
    };
    let held = held.map(|held| HeldFile {
        validator: held.validator.as_deref(),
        size: held.size,
    });
    check_resume_start(body, offered.map(|entry| entry.offset), held).map_err(|why| {
        PluginError::invalid_params(format!(
            "fetched file {} starts at byte {}: {why}",
            file.key, file.start_offset
        ))
    })
}

/// `ext` as one of [`FETCHED_EXTENSIONS`], when it is one.
fn known_extension(ext: &str) -> Option<&'static str> {
    FETCHED_EXTENSIONS
        .iter()
        .copied()
        .find(|known| *known == ext)
}

/// The error for a body read that failed: the guest's own error when the
/// body carried one (its code, such as `rate_limited` with its retry
/// delay, decides how the acquire handles it), else `unavailable`.
///
/// # Arguments
///
/// * `key` - The file being read.
/// * `err` - The read's error.
fn read_failure(key: &str, err: std::io::Error) -> PluginError {
    let message = err.to_string();
    match err
        .into_inner()
        .and_then(|inner| inner.downcast::<PluginError>().ok())
    {
        Some(guest) => {
            let mut guest = *guest;
            guest.message = format!("fetched file {key} failed mid-stream: {}", guest.message);
            guest
        }
        None => {
            PluginError::unavailable(format!("fetched file {key} failed mid-stream: {message}"))
        }
    }
}

/// The plugin error for room a scratch budget refused.
///
/// # Arguments
///
/// * `why` - The budget's refusal.
pub(super) fn denied(why: ScratchDenied) -> PluginError {
    match why {
        ScratchDenied::Full { limit, needed } => {
            PluginError::limit_exceeded(LimitExceeded::new("acquire scratch", limit, needed))
        }
        ScratchDenied::Unknown(_) => PluginError::unavailable(why.to_string()),
    }
}

/// The error of a local write to the file with `key`.
fn io_failure(key: &str, err: &std::io::Error) -> PluginError {
    PluginError::internal(format!("cannot write fetched file {key}: {err}"))
}

#[cfg(test)]
#[path = "fetch_drain_tests.rs"]
mod tests;
