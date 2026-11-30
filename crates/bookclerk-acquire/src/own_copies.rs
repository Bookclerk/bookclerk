//! Taking an edition this node already stores to fill another of its
//! destinations.
//!
//! When some of a node's destinations hold an acquired edition and others
//! lack it, the acquire fills the missing ones through its own pipeline
//! from the stored copy instead of the store (copy sources ADR). The
//! stored copy is offered as a [`LibraryCopy`] ([`OwnCopies`]): every file
//! of the main output's copy, parts numbered in playing order, read from
//! the destination that holds it. The pipeline then converts, names and
//! records the files for each missing destination as it would a store
//! download, so an edition in parts, a destination that also receives
//! another copy, and the store's catalog record no longer need a store
//! fetch.

use std::path::Path;
use std::sync::Arc;

use bookclerk_library::control_plane::{stored_copy_files, StoredCopyFile};
use bookclerk_library::{FileProbe, FileRole, LibraryStore};
use bookclerk_storage::StorageBackend;

use crate::library_copies::{
    LibraryCopies, LibraryCopy, LibraryCopyError, LibraryCopyFile, LibraryCopyListing,
};

/// One destination of this node that stores the edition.
pub(crate) struct Holder {
    /// The destination id, as `edition_files` names it.
    pub id: String,
    /// Its backend, read from.
    pub backend: Box<dyn StorageBackend>,
}

/// Offers the copy this node stores of one edition, from the first of
/// its destinations that holds the edition's primary audio.
pub(crate) struct OwnCopies {
    /// This node's library: where the edition's files are recorded.
    library: LibraryStore,
    /// The edition.
    edition_id: String,
    /// The main output's primary audio key, as the acquire plan knows it
    /// (on the primary destination where that holds the title): it names
    /// which of the stored copies (`output.copies`) is offered, whichever
    /// holder is read, so a holder that keeps only another copy is passed
    /// over.
    main_key: String,
    /// Destinations that hold the edition, the preferred first.
    holders: Vec<Holder>,
    /// True when a destination being filled keeps the store's catalog
    /// record, so only a holder whose record is still there is offered.
    wants_record: bool,
}

impl OwnCopies {
    /// Offers `edition_id` from `holders`, in order.
    pub(crate) fn new(
        library: LibraryStore,
        edition_id: String,
        main_key: String,
        holders: Vec<Holder>,
    ) -> Self {
        Self {
            library,
            edition_id,
            main_key,
            holders,
            wants_record: false,
        }
    }

    /// The same source, offering a copy only from a holder that still
    /// stores the catalog record when `wants_record`: a destination that
    /// keeps the record would otherwise be filled without it. With no such
    /// holder nothing is offered, and the title is downloaded instead.
    #[must_use]
    pub(crate) fn wanting_record(mut self, wants_record: bool) -> Self {
        self.wants_record = wants_record;
        self
    }
}

#[async_trait::async_trait]
impl LibraryCopies for OwnCopies {
    async fn copy_of(&self, listing: LibraryCopyListing<'_>) -> Option<Box<dyn LibraryCopy>> {
        // The first complete copy, kept while a later holder may still
        // carry the store's catalog record beside the same audio.
        let mut first: Option<OwnCopy> = None;
        for holder in &self.holders {
            let files = match stored_copy_files(
                &self.library,
                &self.edition_id,
                &holder.id,
                &self.main_key,
            )
            .await
            {
                Ok(Some(files)) => files,
                Ok(None) => continue,
                Err(err) => {
                    tracing::warn!(
                        destination = %holder.id,
                        error = %err,
                        "could not read the stored copy's files"
                    );
                    continue;
                }
            };
            let keys: Vec<String> = files.iter().map(|file| file.key.clone()).collect();
            let sizes = match holder.backend.head_many(&keys).await {
                Ok(sizes) if sizes.len() == files.len() => sizes,
                Ok(_) => continue,
                Err(err) => {
                    tracing::debug!(
                        destination = %holder.id,
                        error = %err,
                        "the destination holding the copy did not answer"
                    );
                    continue;
                }
            };
            let mut listed = Vec::with_capacity(files.len());
            for (file, size) in files.iter().zip(sizes) {
                // A recorded file that is gone makes the copy incomplete.
                let Some(size) = size.map(|probe| probe.size) else {
                    listed.clear();
                    break;
                };
                listed.push(LibraryCopyFile {
                    name: file.name.clone(),
                    role: file.role,
                    size,
                    track: file.track,
                });
            }
            if listed.is_empty() {
                continue;
            }
            // An empty record is not taken from a copy, so it does not
            // count as one.
            let with_record = listed.iter().any(|file| {
                file.role == FileRole::Sidecar
                    && file.size > 0
                    && crate::library_copies::is_catalog_record(&file.name)
            });
            let copy = OwnCopy {
                // The node's own acquired copy of this title stands for
                // the title's own store, so it is taken without asking the
                // store; where its audio really came from stays on its
                // probe ([`LibraryCopy::probe`]).
                store: listing.store.to_owned(),
                recorded_store: files.first().and_then(|file| file.source_store.clone()),
                listed,
                files,
                backend: holder.backend.clone_box(),
            };
            // Every holder offers the main output's same copy, so the one
            // that also keeps the catalog record is taken: a destination
            // that wants the record then gets it.
            if with_record {
                return Some(Box::new(copy));
            }
            first.get_or_insert(copy);
        }
        // A holder whose recorded catalog record is gone was passed over as
        // incomplete; a copy without the record does not fill a
        // destination that keeps it.
        if self.wants_record {
            return None;
        }
        first.map(|copy| Box::new(copy) as Box<dyn LibraryCopy>)
    }
}

/// The copy one destination of this node holds.
struct OwnCopy {
    /// The title's own store, which this copy is taken as.
    store: String,
    /// The store its audio was downloaded from, when recorded.
    recorded_store: Option<String>,
    /// The files as the pipeline lists them.
    listed: Vec<LibraryCopyFile>,
    /// The same files with their keys and probe.
    files: Vec<StoredCopyFile>,
    /// The destination read from.
    backend: Box<dyn StorageBackend>,
}

#[async_trait::async_trait]
impl LibraryCopy for OwnCopy {
    fn source_store(&self) -> Option<&str> {
        Some(&self.store)
    }

    fn probe(&self) -> FileProbe {
        let primary = self.files.first();
        FileProbe {
            content_type: primary
                .and_then(|file| file.content_type.clone())
                .unwrap_or_default(),
            bitrate_kbps: primary.and_then(|file| file.bitrate_kbps),
            lossless: primary.is_some_and(|file| file.lossless),
            source_store: self
                .recorded_store
                .clone()
                .or_else(|| Some(self.store.clone())),
        }
    }

    fn files(&self) -> &[LibraryCopyFile] {
        &self.listed
    }

    fn stored_here(&self) -> bool {
        true
    }

    async fn fetch_file(&self, index: usize, dest: &Path) -> Result<(), LibraryCopyError> {
        let file = self
            .files
            .get(index)
            .ok_or("no such file in the stored copy")?;
        let (_, mut body) = self.backend.get_stream(&file.key, None).await?;
        let mut out = tokio::fs::File::create(dest).await?;
        tokio::io::copy(&mut body, &mut out).await?;
        tokio::io::AsyncWriteExt::flush(&mut out).await?;
        Ok(())
    }

    async fn taken(&self) -> Result<(), LibraryCopyError> {
        // The node's own copy: nothing to record about where it came from.
        Ok(())
    }
}

/// Asks `own` first, then `then` (the libraries this install joined).
pub(crate) struct OwnFirst {
    /// This node's own stored copy.
    pub own: Arc<dyn LibraryCopies>,
    /// Who else is asked, if anyone.
    pub then: Option<Arc<dyn LibraryCopies>>,
}

#[async_trait::async_trait]
impl LibraryCopies for OwnFirst {
    async fn copy_of(&self, listing: LibraryCopyListing<'_>) -> Option<Box<dyn LibraryCopy>> {
        if let Some(copy) = self.own.copy_of(listing).await {
            return Some(copy);
        }
        match &self.then {
            Some(then) => then.copy_of(listing).await,
            None => None,
        }
    }
}
