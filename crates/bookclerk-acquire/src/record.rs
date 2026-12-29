//! Records every file key an acquire writes (`edition_files`).
//!
//! [`RecordingBackend`] wraps one destination's backend for one acquire
//! run and records each key the run writes against the title's edition,
//! just before the write, on that destination
//! ([`LibraryStore::record_edition_file`]).
//! The library's primary audio and PDF keys say nothing of a title's
//! chapter or part files and sidecars, so this record is what lets the
//! owner refuse a host upload another title's files in a folder titles
//! share, wherever the acquire wrote them.
//!
//! Every backend of one acquire run shares an [`AcquireRun`]: the run's own
//! writer id ([`AcquireWriter`]), so a write that fails releases exactly the
//! record this run made for it, and the keys each of the run's copies
//! (`output.copies`) wrote, so no copy writes at a key another copy of the
//! same run wrote, on any destination. Nor does a copy write where an
//! earlier run recorded a file of another copy the library makes.

use std::collections::BTreeMap;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use bookclerk_library::{
    AcquireWriter, AudioStream, CopyHolder, FileOrigin, FileOwner, FileProbe, FileRole,
    LibraryStore, PlayingPosition, RecordedFile, UnlabelledAudio,
};
use bookclerk_storage::{
    ByteRange, ListPage, ObjectInfo, ObjectMeta, ObjectProbe, PutStreamResult, StorageBackend,
    StorageError,
};
use bytes::Bytes;
use tokio::io::AsyncRead;

use bookclerk_config::{DestinationId, OutputCopy};

use crate::destinations::{AcquireDestination, AcquireDestinations};
use crate::library_copies::StoredFrom;

/// What every recording backend of one acquire run shares.
#[derive(Debug)]
pub(crate) struct AcquireRun {
    /// The writer id the run records its keys under.
    writer: AcquireWriter,
    /// Each key a copy of this run wrote (or is writing), with that copy.
    /// Keys are compared across destinations: the library finds a copy's
    /// files by key, so two copies at one key, even on two destinations,
    /// would let it take one for the other.
    copy_keys: Mutex<BTreeMap<String, OutputCopy>>,
    /// The library copies whose files, recorded by earlier runs, no copy
    /// of this run may replace: every copy the library makes.
    guarded: Vec<OutputCopy>,
    /// Whether audio of the edition recorded with no copy holds its key
    /// against this run's copies too.
    unlabelled: UnlabelledAudio,
}

impl AcquireRun {
    /// A new run with a writer id of its own, guarding no earlier copy's
    /// files.
    pub(crate) fn new() -> Arc<Self> {
        Self::guarding(Vec::new())
    }

    /// A new run with a writer id of its own whose copies never write
    /// where an earlier run recorded a file of another of the `guarded`
    /// copies ([`LibraryStore::key_held_by_another_copy`]).
    pub(crate) fn guarding(guarded: Vec<OutputCopy>) -> Arc<Self> {
        Self::with_guard(
            AcquireWriter::for_run(),
            guarded,
            UnlabelledAudio::Replaceable,
        )
    }

    /// [`Self::guarding`], recording under `writer` instead of a writer of
    /// its own ([`crate::AcquireRequest::record_as`]).
    pub(crate) fn guarding_as(writer: AcquireWriter, guarded: Vec<OutputCopy>) -> Arc<Self> {
        Self::with_guard(writer, guarded, UnlabelledAudio::Replaceable)
    }

    /// A run that adds a copy to a stored edition (a convert): as
    /// [`Self::guarding`], and it never writes over the edition's audio
    /// recorded with no copy either.
    pub(crate) fn converting(guarded: Vec<OutputCopy>) -> Arc<Self> {
        Self::with_guard(AcquireWriter::for_run(), guarded, UnlabelledAudio::Guarded)
    }

    /// A new run recording under `writer`, with the given guard.
    fn with_guard(
        writer: AcquireWriter,
        guarded: Vec<OutputCopy>,
        unlabelled: UnlabelledAudio,
    ) -> Arc<Self> {
        Arc::new(Self {
            writer,
            copy_keys: Mutex::default(),
            guarded,
            unlabelled,
        })
    }

    /// Claims `key` for `copy` within this run.
    ///
    /// # Returns
    ///
    /// The other copy of this run that already wrote `key`, when there is
    /// one; `key` is then left to it.
    fn claim_for_copy(&self, key: &str, copy: &OutputCopy) -> Option<OutputCopy> {
        // A poisoned lock still holds the keys it last stored.
        let mut keys = self
            .copy_keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match keys.get(key) {
            Some(other) if other != copy => Some(other.clone()),
            Some(_) => None,
            None => {
                keys.insert(key.to_owned(), copy.clone());
                None
            }
        }
    }
}

/// The language a copy made once per language is writing now, shared by
/// every recording backend of that copy's destinations: the per-language
/// loop sets it before each language's files are stored, and each audio
/// row records it (`copy_language`). Unset for every other copy.
#[derive(Debug, Clone, Default)]
pub(crate) struct CopyLanguage(Arc<Mutex<Option<String>>>);

impl CopyLanguage {
    /// Records later audio files of the copy as written in `language`
    /// (normalized, `en`), or in no one language when `None`.
    pub(crate) fn set(&self, language: Option<&str>) {
        // A poisoned lock still holds the language it last stored.
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = language.map(str::to_owned);
    }

    /// The language audio files of the copy are being written in now.
    fn get(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// One destination's backend whose writes are recorded for one edition.
pub(crate) struct RecordingBackend {
    /// The destination's own backend.
    inner: Box<dyn StorageBackend>,
    /// The library the record goes to.
    library: LibraryStore,
    /// The destination's id.
    destination: DestinationId,
    /// The edition the acquire writes.
    owner: FileOwner,
    /// Plain id of the storefront the acquire downloads from, when it is
    /// one a file row may name ([`source_store_of`]).
    source_store: Option<String>,
    /// The storefront the stored audio came from instead, once a
    /// library's copy from another store replaced the acquire's own
    /// download.
    stored_from: StoredFrom,
    /// The pool whose confined worker probes written audio.
    media: Arc<bookclerk_media::MediaPool>,
    /// The first audio key this run wrote here: its primary audio. Every
    /// later audio key (another part or chapter file) is a
    /// [`FileRole::Part`].
    primary: Arc<Mutex<Option<String>>>,
    /// Every audio key this run recorded here, in the order it first wrote
    /// them, which is the order they play in: the pipeline stores a title's
    /// parts and chapter files in turn.
    played: Arc<Mutex<Vec<String>>>,
    /// The library copy (`output.copies`) this run writes here, named on
    /// the row of each audio file; `None` names no copy.
    copy: Option<OutputCopy>,
    /// The language that copy is writing now, when it is made once per
    /// language.
    language: CopyLanguage,
    /// What the run's backends share.
    run: Arc<AcquireRun>,
}

/// A key recorded for a write that is about to start
/// ([`RecordingBackend::record_with_origin`]).
struct StartedWrite {
    /// The role the key was recorded with.
    role: FileRole,
    /// Whether the record is new or the edition's earlier one.
    recorded: RecordedFile,
    /// Where an earlier record says the primary audio came from, put back
    /// when the write fails and left that audio in place.
    earlier_origin: FileOrigin,
    /// The primary audio stored under an earlier record before the write;
    /// `None` when the destination could not say.
    earlier_file: Option<StoredFile>,
}

/// What tells one stored file from the next at its key: `None` for no file.
type StoredFile = Option<FileMark>;

/// The marks a destination gives a file that change when its bytes do.
#[derive(Debug, PartialEq, Eq)]
struct FileMark {
    /// Size in bytes.
    size: u64,
    /// Entity tag.
    etag: Option<String>,
    /// Change signature.
    signature: Option<String>,
    /// Last modification, in UTC unix milliseconds.
    modified_at_ms: Option<u64>,
    /// Version id on a versioned bucket.
    version_id: Option<String>,
}

impl RecordingBackend {
    /// The role of `key` ([`FileRole::for_key`]): the first audio key
    /// written is the primary audio, and becomes the reference that makes
    /// every later audio key a part.
    fn role_of(&self, key: &str) -> FileRole {
        // A poisoned lock still holds the key it last stored.
        let mut primary = self
            .primary
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let role = FileRole::for_key(key, primary.as_deref());
        if role == FileRole::Audio && primary.is_none() {
            *primary = Some(key.to_owned());
        }
        role
    }

    /// Where audio `key` plays among the files this run writes here: after
    /// every audio key written before it. A key written again (a retried
    /// write) keeps its place.
    fn position_of(&self, key: &str) -> Option<PlayingPosition> {
        // A poisoned lock still holds the keys it last stored.
        let mut played = self
            .played
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let index = played
            .iter()
            .position(|earlier| earlier == key)
            .unwrap_or_else(|| {
                played.push(key.to_owned());
                played.len() - 1
            });
        PlayingPosition::from_index(index)
    }

    /// Probes the audio file just written at `key` from `path` and stores
    /// the result on its row, with the storefront the copy came from
    /// ([`LibraryStore::set_written_file_probe`]).
    ///
    /// Only audio is probed (the primary file, parts and chapters). A file
    /// that cannot be probed (a format the tag reader does not know, or no
    /// confined worker where one is required) keeps a row with no probe:
    /// the file is stored either way, and the acquire does not fail for it.
    ///
    /// A walk on another node sharing the destination may have probed the
    /// bytes this write replaced, so whenever no probe of the new file can
    /// be stored the row's probe is cleared instead
    /// ([`LibraryStore::clear_edition_file_probe`]).
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::Other`] when neither a probe of the new file
    /// nor the clear could be written: the write then fails, and the retry
    /// records the key again, which drops any probe of the old bytes.
    async fn probe(&self, key: &str, path: &Path, role: FileRole) -> bookclerk_storage::Result<()> {
        match role {
            FileRole::Audio | FileRole::Part | FileRole::Chapter => {}
            FileRole::Pdf
            | FileRole::Cover
            | FileRole::Sidecar
            | FileRole::Transcript
            | FileRole::Epub => return Ok(()),
        }
        let probed = match self.media.probe_file(path).await {
            Ok(probed) => probed,
            Err(err) => {
                tracing::debug!(key, error = %err, "written audio file was not probed");
                return self.clear_probe(key).await;
            }
        };
        let probe = FileProbe {
            content_type: probed.content_type.to_owned(),
            bitrate_kbps: probed
                .bitrate_kbps
                .map(|kbps| kbps.min(FileProbe::MAX_BITRATE_KBPS)),
            lossless: probed.lossless,
            source_store: self
                .stored_from
                .get()
                .and_then(|store| source_store_of(&store))
                .or_else(|| self.source_store.clone()),
        };
        let destination = self.destination.as_str();
        let streams = AudioStream::all_from_tags(&probed.streams, probed.duration_ms);
        match self
            .library
            .set_written_file_probe(
                destination,
                key,
                &self.owner,
                &self.run.writer,
                &probe,
                &streams,
            )
            .await
        {
            // Stored, or another edition or a later write took the key
            // over: nothing to describe.
            Ok(_) => Ok(()),
            Err(err) => {
                tracing::warn!(key, error = %err, "could not store a file's probe result");
                self.clear_probe(key).await
            }
        }
    }

    /// Marks the row of an audio `key` written without a local file to
    /// probe (a streamed, copied, renamed or in-memory write) complete, with
    /// no probe, so the background probe walk describes it later. Other
    /// roles were recorded complete and are left alone.
    ///
    /// Best effort: the write itself already happened (a rename's source is
    /// gone), so failing it would make the caller retry a write that cannot
    /// be repeated. A row left incomplete is logged; the probe walk skips it
    /// until the next write of the key completes it.
    async fn complete_unprobed(&self, key: &str, role: FileRole) {
        let completed = match role {
            FileRole::Audio | FileRole::Part | FileRole::Chapter => self.clear_probe(key).await,
            FileRole::Pdf
            | FileRole::Cover
            | FileRole::Sidecar
            | FileRole::Transcript
            | FileRole::Epub => Ok(()),
        };
        if let Err(err) = completed {
            tracing::warn!(key, error = %err, "could not mark a written file's record complete");
        }
    }

    /// Clears the probe on the row of `key` when no probe of the file just
    /// written could be stored, so no probe of the bytes it replaced stands.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::Other`] when the clear cannot be written.
    async fn clear_probe(&self, key: &str) -> bookclerk_storage::Result<()> {
        self.library
            .clear_edition_file_probe(
                self.destination.as_str(),
                key,
                &self.owner,
                &self.run.writer,
            )
            .await
            .map(|_| ())
            .map_err(|err| {
                StorageError::Other(anyhow::anyhow!(
                    "could not clear the probe of a replaced file: {err}"
                ))
            })
    }

    /// Records `key` for the edition before it is written, with the role
    /// [`Self::role_of`] gives it, under the run's writer.
    ///
    /// # Returns
    ///
    /// The role, and whether the record is new
    /// ([`RecordedFile::New`]: [`Self::release`] it when the write fails).
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::Other`] when the record cannot be written,
    /// when another live edition holds `key`, or when another copy of this
    /// run already wrote `key` ([`AcquireRun::claim_for_copy`]) or an
    /// earlier run recorded it for another copy the library makes; the write
    /// is then not attempted, so no file goes unrecorded and no edition's
    /// or copy's file is replaced by another's.
    async fn record(&self, key: &str) -> bookclerk_storage::Result<(FileRole, RecordedFile)> {
        if let Some(copy) = &self.copy {
            // The record is read before the key is claimed in the run, so a
            // write it refuses leaves the key to the copy that holds it.
            let earlier = self
                .library
                .key_held_by_another_copy(
                    &self.owner,
                    key,
                    copy,
                    &self.run.guarded,
                    self.run.unlabelled,
                )
                .await
                .map_err(|err| {
                    StorageError::Other(anyhow::anyhow!("could not read a title's files: {err}"))
                })?;
            if let Some(holder) = earlier {
                return Err(copy_collision(key, &holder, copy));
            }
            if let Some(other) = self.run.claim_for_copy(key, copy) {
                return Err(copy_collision(key, &CopyHolder::Copy(other), copy));
            }
        }
        let role = self.role_of(key);
        let (copy, position) = match role {
            FileRole::Audio | FileRole::Part | FileRole::Chapter => {
                (self.copy.as_ref(), self.position_of(key))
            }
            FileRole::Pdf
            | FileRole::Cover
            | FileRole::Sidecar
            | FileRole::Transcript
            | FileRole::Epub => (None, None),
        };
        let language = copy.and_then(|_| self.language.get());
        let recorded = self
            .library
            .record_run_edition_file(
                self.destination.as_str(),
                key,
                &self.owner,
                role,
                copy,
                language.as_deref(),
                position,
                &self.run.writer,
            )
            .await
            .map_err(|err| {
                StorageError::Other(anyhow::anyhow!("could not record a title's file: {err}"))
            })?;
        match recorded {
            RecordedFile::New | RecordedFile::TakenOver => Ok((role, recorded)),
            RecordedFile::Refused => Err(StorageError::Other(anyhow::anyhow!(
                "{key} is another edition's file; refusing to replace it"
            ))),
        }
    }

    /// After a write of `key` failed: releases the record [`Self::record`]
    /// made when it was new, so a later host upload of the same title may
    /// claim the key. A record that was already the edition's stays, since
    /// its earlier file may still be there, and is marked complete again
    /// with no probe (`role` says whether it is probed) and with the origin
    /// its earlier file had, unless the destination shows another file at
    /// `key` now: a write can fail after it replaced the bytes (its metadata
    /// did not land, say), and those came from where this run got them. A
    /// destination that can't say which file it holds is most likely one the
    /// write never reached, so the earlier origin goes back then too. Best
    /// effort: a release that fails is logged, and the write's own error is
    /// what the caller sees.
    async fn release(&self, key: &str, started: StartedWrite) {
        let StartedWrite {
            role,
            recorded,
            earlier_origin,
            earlier_file,
        } = started;
        match recorded {
            RecordedFile::New => {}
            RecordedFile::TakenOver => {
                // The record stays (the earlier file may still be there), but
                // it was marked incomplete for this write: complete it again
                // with no probe so the probe walk describes whatever bytes
                // the destination kept.
                let replaced = role == FileRole::Audio
                    && match (earlier_file, self.stored_file(key).await) {
                        (Some(earlier), Some(now @ Some(_))) => earlier != now,
                        _ => false,
                    };
                if !replaced {
                    if let Err(err) = self.record_origin(key, role, &earlier_origin).await {
                        tracing::warn!(key, error = %err, "could not put a kept file's origin back");
                    }
                }
                self.complete_unprobed(key, role).await;
                return;
            }
            RecordedFile::Refused => return,
        }
        if let Err(err) = self
            .library
            .release_run_edition_file(self.destination.as_str(), key, &self.run.writer)
            .await
        {
            tracing::warn!(key, error = %err, "could not release a failed write's file record");
        }
    }

    /// The file the destination holds at `key`, or `None` when it can't say.
    async fn stored_file(&self, key: &str) -> Option<StoredFile> {
        match self.inner.head(key).await {
            Ok(found) => Some(found.map(|file| FileMark {
                size: file.size,
                etag: file.etag,
                signature: file.signature,
                modified_at_ms: file.modified_at_ms,
                version_id: file.version_id,
            })),
            Err(err) => {
                tracing::debug!(key, error = %err, "could not read which file a key holds");
                None
            }
        }
    }

    /// Records `key` for a write that is about to start ([`Self::record`]),
    /// with where the copy came from: what it cuts from the store's
    /// timeline, and the branch that sent it.
    ///
    /// The origin goes in before the bytes: were it written after them, a
    /// failure in between would leave a file whose origin nobody knows, and the
    /// next acquire finds the file there and never writes it again. When it
    /// can't be written no byte is, so the write is tried again whole.
    ///
    /// # Errors
    ///
    /// Returns the record's refusal, or [`StorageError::Other`] when the
    /// origin can't be read or written; the record is then released.
    async fn record_with_origin(&self, key: &str) -> bookclerk_storage::Result<StartedWrite> {
        let (role, recorded) = self.record(key).await?;
        let mut started = StartedWrite {
            role,
            recorded,
            earlier_origin: FileOrigin::default(),
            earlier_file: None,
        };
        if role == FileRole::Audio && recorded == RecordedFile::TakenOver {
            started.earlier_file = self.stored_file(key).await;
            match self
                .library
                .file_origin(self.destination.as_str(), key)
                .await
            {
                Ok(origin) => started.earlier_origin = origin,
                Err(err) => {
                    // Nothing changed the origin yet, so there is none to put
                    // back; the record is complete again as it was.
                    self.complete_unprobed(key, role).await;
                    return Err(StorageError::Other(anyhow::anyhow!(
                        "could not read where a stored copy came from: {err}"
                    )));
                }
            }
        }
        if let Err(err) = self
            .record_origin(key, role, &self.stored_from.recorded())
            .await
        {
            self.release(key, started).await;
            return Err(err);
        }
        Ok(started)
    }

    /// Records `key` ([`Self::record_with_origin`]), runs `write`, and releases
    /// a new record when the write fails ([`Self::release`]).
    ///
    /// # Returns
    ///
    /// The role the key was recorded with.
    ///
    /// # Errors
    ///
    /// Returns the record's refusal or the write's error.
    async fn recorded_write<F>(&self, key: &str, write: F) -> bookclerk_storage::Result<FileRole>
    where
        F: std::future::Future<Output = bookclerk_storage::Result<()>>,
    {
        let started = self.record_with_origin(key).await?;
        if let Err(err) = write.await {
            self.release(key, started).await;
            return Err(err);
        }
        if started.recorded == RecordedFile::TakenOver {
            self.record_language(key, started.role).await?;
        }
        Ok(started.role)
    }

    /// Records `origin` as where the copy at `key` came from
    /// ([`LibraryStore::set_written_file_origin`]), on its primary audio's
    /// row, where [`LibraryStore::set_copy_stored`] reads the cut. The
    /// copy's other files share its origin and say nothing.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::Other`] when it cannot be written.
    async fn record_origin(
        &self,
        key: &str,
        role: FileRole,
        origin: &FileOrigin,
    ) -> bookclerk_storage::Result<()> {
        if role != FileRole::Audio {
            return Ok(());
        }
        self.library
            .set_written_file_origin(
                self.destination.as_str(),
                key,
                &self.owner,
                &self.run.writer,
                origin,
            )
            .await
            .map(|_| ())
            .map_err(|err| {
                StorageError::Other(anyhow::anyhow!(
                    "could not record where a written copy came from: {err}"
                ))
            })
    }

    /// Records the language the copy wrote `key` in, once its write over a
    /// key the edition already held has landed: the take-over left the
    /// row's earlier language, which a failed write keeps
    /// ([`LibraryStore::set_written_file_language`]).
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::Other`] when the language cannot be written:
    /// the write then fails, and the retry records the key again.
    async fn record_language(&self, key: &str, role: FileRole) -> bookclerk_storage::Result<()> {
        match role {
            FileRole::Audio | FileRole::Part | FileRole::Chapter => {}
            FileRole::Pdf
            | FileRole::Cover
            | FileRole::Sidecar
            | FileRole::Transcript
            | FileRole::Epub => return Ok(()),
        }
        if self.copy.is_none() {
            return Ok(());
        }
        let language = self.language.get();
        self.library
            .set_written_file_language(
                self.destination.as_str(),
                key,
                &self.owner,
                &self.run.writer,
                language.as_deref(),
            )
            .await
            .map(|_| ())
            .map_err(|err| {
                StorageError::Other(anyhow::anyhow!(
                    "could not record a written file's language: {err}"
                ))
            })
    }
}

/// The refusal of a write of `key` by `copy` where `holder` is.
fn copy_collision(key: &str, holder: &CopyHolder, copy: &OutputCopy) -> StorageError {
    StorageError::Other(anyhow::anyhow!(
        "{key} is {holder}; the {copy} copy would replace it \
         (give the destinations templates or path limits that keep each \
         copy's folder apart)"
    ))
}

/// `source` as a file row may name it: a store's plain id (lowercase
/// letters, digits, `_`, `-` and `.`, at most
/// [`FileProbe::MAX_CONTENT_TYPE_BYTES`] bytes). Anything else is left out,
/// so an odd plugin id costs the row its source and not the probe.
fn source_store_of(source: &str) -> Option<String> {
    let plain = !source.is_empty()
        && source.len() <= FileProbe::MAX_CONTENT_TYPE_BYTES
        && source
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'));
    plain.then(|| source.to_owned())
}

/// `destinations` with each backend wrapped in a [`RecordingBackend`] for
/// the edition `owner`; the same backends unwrapped when the title has no
/// library row (`None`), since there is no edition to record them for.
pub(crate) fn recording_destinations(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    owner: Option<&FileOwner>,
    source: &str,
    stored_from: &StoredFrom,
    run: &Arc<AcquireRun>,
) -> AcquireDestinations {
    recording_destinations_probed_by(
        library,
        destinations,
        owner,
        source,
        stored_from,
        bookclerk_media::pool(),
        run,
    )
}

/// [`recording_destinations`] whose audio rows name the library copy
/// `copy` the run writes, and the language `language` holds while that
/// copy is made once per language, and whose first audio key on each
/// destination is that copy's primary audio.
#[allow(clippy::too_many_arguments)]
pub(crate) fn recording_copy_destinations(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    owner: Option<&FileOwner>,
    source: &str,
    stored_from: &StoredFrom,
    copy: &OutputCopy,
    language: &CopyLanguage,
    run: &Arc<AcquireRun>,
) -> AcquireDestinations {
    recording_with(
        library,
        destinations,
        owner,
        source,
        stored_from,
        bookclerk_media::pool(),
        Some((copy, language)),
        run,
    )
}

/// [`recording_destinations`] whose written audio is probed through
/// `media` instead of the process-wide pool.
pub(crate) fn recording_destinations_probed_by(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    owner: Option<&FileOwner>,
    source: &str,
    stored_from: &StoredFrom,
    media: Arc<bookclerk_media::MediaPool>,
    run: &Arc<AcquireRun>,
) -> AcquireDestinations {
    recording_with(
        library,
        destinations,
        owner,
        source,
        stored_from,
        media,
        None,
        run,
    )
}

/// The recording wrap of [`recording_destinations_probed_by`], naming
/// `copy` and the language it writes now on audio rows, for the run `run`.
#[allow(clippy::too_many_arguments)]
fn recording_with(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    owner: Option<&FileOwner>,
    source: &str,
    stored_from: &StoredFrom,
    media: Arc<bookclerk_media::MediaPool>,
    copy: Option<(&OutputCopy, &CopyLanguage)>,
    run: &Arc<AcquireRun>,
) -> AcquireDestinations {
    let items = destinations
        .items
        .iter()
        .map(|item| AcquireDestination {
            id: item.id.clone(),
            backend: match owner {
                Some(owner) => Box::new(RecordingBackend {
                    inner: item.backend.clone_box(),
                    library: library.clone(),
                    destination: item.id.clone(),
                    owner: owner.clone(),
                    source_store: source_store_of(source),
                    stored_from: stored_from.clone(),
                    media: Arc::clone(&media),
                    primary: Arc::default(),
                    played: Arc::default(),
                    copy: copy.map(|(copy, _)| copy.clone()),
                    language: copy
                        .map(|(_, language)| language.clone())
                        .unwrap_or_default(),
                    run: Arc::clone(run),
                }),
                None => item.backend.clone_box(),
            },
            options: item.options.clone(),
            filter: item.filter.clone(),
        })
        .collect();
    AcquireDestinations {
        items,
        primary: destinations.primary.clone(),
        multi_destination: destinations.multi_destination,
        store: destinations.store,
    }
}

#[async_trait::async_trait]
impl StorageBackend for RecordingBackend {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn instance_id(&self) -> String {
        self.inner.instance_id()
    }

    fn scan_placement(&self) -> Option<String> {
        self.inner.scan_placement()
    }

    fn clone_box(&self) -> Box<dyn StorageBackend> {
        Box::new(Self {
            inner: self.inner.clone_box(),
            library: self.library.clone(),
            destination: self.destination.clone(),
            owner: self.owner.clone(),
            source_store: self.source_store.clone(),
            stored_from: self.stored_from.clone(),
            media: Arc::clone(&self.media),
            primary: Arc::clone(&self.primary),
            played: Arc::clone(&self.played),
            copy: self.copy.clone(),
            language: self.language.clone(),
            run: Arc::clone(&self.run),
        })
    }

    async fn put(&self, key: &str, data: Bytes, meta: ObjectMeta) -> bookclerk_storage::Result<()> {
        let role = self
            .recorded_write(key, self.inner.put(key, data, meta))
            .await?;
        self.complete_unprobed(key, role).await;
        Ok(())
    }

    async fn put_file(
        &self,
        key: &str,
        path: &Path,
        meta: ObjectMeta,
    ) -> bookclerk_storage::Result<()> {
        let role = self
            .recorded_write(key, self.inner.put_file(key, path, meta))
            .await?;
        self.probe(key, path, role).await?;
        Ok(())
    }

    async fn get(&self, key: &str) -> bookclerk_storage::Result<Bytes> {
        self.inner.get(key).await
    }

    async fn exists(&self, key: &str) -> bookclerk_storage::Result<bool> {
        self.inner.exists(key).await
    }

    async fn list(&self, prefix: &str) -> bookclerk_storage::Result<Vec<ObjectInfo>> {
        self.inner.list(prefix).await
    }

    async fn list_audio(&self, prefix: &str) -> bookclerk_storage::Result<Vec<ObjectInfo>> {
        self.inner.list_audio(prefix).await
    }

    async fn probe(&self, key: &str) -> bookclerk_storage::Result<ObjectProbe> {
        self.inner.probe(key).await
    }

    async fn copy(&self, from: &str, to: &str) -> bookclerk_storage::Result<()> {
        let role = self.recorded_write(to, self.inner.copy(from, to)).await?;
        self.complete_unprobed(to, role).await;
        Ok(())
    }

    async fn rename(&self, from: &str, to: &str) -> bookclerk_storage::Result<()> {
        let role = self.recorded_write(to, self.inner.rename(from, to)).await?;
        self.complete_unprobed(to, role).await;
        Ok(())
    }

    async fn delete(&self, key: &str) -> bookclerk_storage::Result<()> {
        self.inner.delete(key).await
    }

    async fn head(&self, key: &str) -> bookclerk_storage::Result<Option<ObjectProbe>> {
        self.inner.head(key).await
    }

    async fn list_page(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: u32,
    ) -> bookclerk_storage::Result<ListPage> {
        self.inner.list_page(prefix, cursor, limit).await
    }

    async fn get_stream(
        &self,
        key: &str,
        range: Option<ByteRange>,
    ) -> bookclerk_storage::Result<(ObjectProbe, Pin<Box<dyn AsyncRead + Send>>)> {
        self.inner.get_stream(key, range).await
    }

    async fn put_stream(
        &self,
        key: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        meta: ObjectMeta,
    ) -> bookclerk_storage::Result<PutStreamResult> {
        // A transfer's staged bytes are no file of the edition: recorded,
        // they would take the primary audio's place, and the final key
        // would be a part that records no cut.
        if bookclerk_storage::is_transfer_stage_key(key) {
            return self.inner.put_stream(key, body, meta).await;
        }
        let started = self.record_with_origin(key).await?;
        match self.inner.put_stream(key, body, meta).await {
            Ok(put) => {
                self.complete_unprobed(key, started.role).await;
                Ok(put)
            }
            Err(err) => {
                self.release(key, started).await;
                Err(err)
            }
        }
    }

    fn supports_server_copy(&self) -> bool {
        self.inner.supports_server_copy()
    }

    async fn touch_file(
        &self,
        key: &str,
        created: Option<SystemTime>,
        modified: Option<SystemTime>,
    ) -> bookclerk_storage::Result<()> {
        self.inner.touch_file(key, created, modified).await
    }
}
