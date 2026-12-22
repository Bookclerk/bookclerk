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

use bookclerk_control_plane::{stored_copy_files, StoredCopyFile};
use bookclerk_library::{CopyTimelineCut, FileProbe, FileRole, LibraryStore};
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
    /// What the destinations being filled want beside the audio: only a
    /// holder that still stores all of it is offered.
    wants: Companions,
    /// What happens when no holder stores all of `wants`.
    unmet: Unmet,
}

/// What [`OwnCopies`] offers when no holder stores everything wanted
/// beside the audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unmet {
    /// Nothing: the store is asked for the title instead.
    AskStore,
    /// The holder with the most of it: the store cannot be asked, and a
    /// recorded companion whose file is gone is left out.
    TakeWhatThereIs,
}

/// The files beside the audio that a destination filled from a stored
/// copy wants, which the copy must carry since nothing else brings them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Companions {
    /// The store's catalog record (`save_metadata_json`).
    pub record: bool,
    /// The cover image (`download_cover`).
    pub cover: bool,
}

impl Companions {
    /// True when a copy that carries a catalog record (`record`) and a
    /// cover (`cover`) carries everything wanted.
    pub(crate) fn met_by(self, record: bool, cover: bool) -> bool {
        (!self.record || record) && (!self.cover || cover)
    }

    /// True when `file` is the store's catalog record.
    pub(crate) fn is_record(role: FileRole, name: &str) -> bool {
        role == FileRole::Sidecar && crate::library_copies::is_catalog_record(name)
    }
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
            wants: Companions::default(),
            unmet: Unmet::AskStore,
        }
    }

    /// The same source, offering a copy only from a holder that still
    /// stores everything in `wants`: a destination that keeps the record or
    /// the cover would otherwise be filled without it. With no such holder
    /// nothing is offered, and the title is downloaded instead.
    #[must_use]
    pub(crate) fn wanting(mut self, wants: Companions) -> Self {
        self.wants = wants;
        self
    }

    /// The same source for a run that cannot ask the store: with no holder
    /// that stores everything wanted, the one with the most of it is
    /// offered, since the audio is worth having without the rest.
    #[must_use]
    pub(crate) fn or_what_there_is(mut self) -> Self {
        self.unmet = Unmet::TakeWhatThereIs;
        self
    }
}

#[async_trait::async_trait]
impl LibraryCopies for OwnCopies {
    async fn copy_of(&self, listing: LibraryCopyListing<'_>) -> Option<Box<dyn LibraryCopy>> {
        // The holder with the most of what is wanted, and how much that is.
        let mut best: Option<(usize, OwnCopy)> = None;
        for holder in &self.holders {
            let mut files = match stored_copy_files(
                &self.library,
                &self.edition_id,
                &holder.id,
                &self.main_key,
            )
            .await
            {
                // Parts are listed in key order, which is their playing
                // order only where it agrees with their numbers: `Part 10`
                // sorts before `Part 2`. A copy whose order is in doubt is
                // not filled from, so the store's ordered parts are taken.
                Ok(Some(files)) if playing_order_is_certain(&files) => files,
                Ok(_) => continue,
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
            let mut sizes = sizes;
            if self.unmet == Unmet::TakeWhatThereIs {
                let mut kept = Vec::with_capacity(sizes.len());
                let mut sized = sizes.into_iter();
                files.retain(|file| {
                    let size = sized.next().flatten();
                    let keep = size.is_some()
                        || matches!(
                            file.role,
                            FileRole::Audio | FileRole::Part | FileRole::Chapter
                        );
                    if keep {
                        kept.push(size);
                    }
                    keep
                });
                sizes = kept;
            }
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
            // The filled destinations' copy leaves out what this one does.
            let primary = files.first().map_or("", |file| file.key.as_str());
            let timeline_cut = match self.library.file_cut(&holder.id, primary).await {
                Ok(cut) => cut,
                Err(err) => {
                    tracing::warn!(
                        destination = %holder.id,
                        error = %err,
                        "could not read what the stored copy cut from the store's timeline"
                    );
                    continue;
                }
            };
            // An empty record or cover is not taken from a copy, so it
            // does not count as one.
            let with_record = listed
                .iter()
                .any(|file| file.size > 0 && Companions::is_record(file.role, &file.name));
            let with_cover = listed
                .iter()
                .any(|file| file.size > 0 && file.role == FileRole::Cover);
            let copy = OwnCopy {
                // The node's own acquired copy of this title stands for
                // the title's own store, so it is taken without asking the
                // store; where its audio really came from stays on its
                // probe ([`LibraryCopy::probe`]).
                store: listing.store.to_owned(),
                timeline_cut,
                recorded_store: files.first().and_then(|file| file.source_store.clone()),
                listed,
                files,
                backend: holder.backend.clone_box(),
            };
            // Every holder offers the main output's same copy, so the first
            // that also keeps what the filled destinations want is taken.
            if self.wants.met_by(with_record, with_cover) {
                return Some(Box::new(copy));
            }
            let has = usize::from(self.wants.record && with_record)
                + usize::from(self.wants.cover && with_cover);
            if best.as_ref().is_none_or(|(most, _)| has > *most) {
                best = Some((has, copy));
            }
        }
        if self.unmet == Unmet::TakeWhatThereIs {
            return best.map(|(_, copy)| Box::new(copy) as Box<dyn LibraryCopy>);
        }
        // A holder whose recorded record or cover is gone was passed over
        // as incomplete, and one without them is not taken: a copy without
        // them does not fill a destination that keeps them.
        None
    }
}

/// Whether the key order of `files`' parts is the order their names
/// number them in: each name must follow the one before it by a number,
/// comparing runs of digits by value. True for `-p001` … `-p012` or
/// `Part 1` … `Part 9`; false for `Part 1`, `Part 10`, `Part 2`, and for
/// names that carry no number to order them by (`Alpha`, `Zebra`), whose
/// key order says nothing of the playing order.
///
/// # Arguments
///
/// * `files` - The stored copy, in the order [`stored_copy_files`] lists it.
fn playing_order_is_certain(files: &[StoredCopyFile]) -> bool {
    let names: Vec<&str> = files
        .iter()
        .filter(|file| file.role == FileRole::Part)
        .map(|file| file.name.as_str())
        .collect();
    names
        .windows(2)
        .all(|pair| numbered_before(pair[0], pair[1]))
}

/// Whether `b` follows `a` by a number: the first place the two names
/// differ is a run of digits in both, and `b`'s is the larger value.
///
/// # Arguments
///
/// * `a`, `b` - The names compared.
///
/// # Returns
///
/// `false` when the names first differ in anything but a number, or not
/// at all.
fn numbered_before(a: &str, b: &str) -> bool {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (da, ra) = split_digits(a);
                let (db, rb) = split_digits(b);
                let (va, vb) = (trim_zeros(da), trim_zeros(db));
                let by_value = va.len().cmp(&vb.len()).then_with(|| va.cmp(vb));
                if by_value.is_ne() {
                    return by_value.is_lt();
                }
                (a, b) = (ra, rb);
            }
            (Some(x), Some(y)) if x == y => (a, b) = (&a[1..], &b[1..]),
            _ => return false,
        }
    }
}

/// `bytes` split after its leading run of ASCII digits.
///
/// # Arguments
///
/// * `bytes` - Bytes that may start with digits.
///
/// # Returns
///
/// The digits, then the rest.
fn split_digits(bytes: &[u8]) -> (&[u8], &[u8]) {
    let end = bytes
        .iter()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(bytes.len());
    bytes.split_at(end)
}

/// `digits` without its leading zeros.
///
/// # Arguments
///
/// * `digits` - A run of ASCII digits.
///
/// # Returns
///
/// The same number's digits with no leading zero.
fn trim_zeros(digits: &[u8]) -> &[u8] {
    let start = digits
        .iter()
        .position(|byte| *byte != b'0')
        .unwrap_or(digits.len());
    &digits[start..]
}

/// The copy one destination of this node holds.
struct OwnCopy {
    /// The title's own store, which this copy is taken as.
    store: String,
    /// The store its audio was downloaded from, when recorded.
    recorded_store: Option<String>,
    /// How much of the store's timeline it leaves out, when recorded.
    timeline_cut: Option<CopyTimelineCut>,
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

    fn timeline_cut(&self) -> Option<CopyTimelineCut> {
        self.timeline_cut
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A part file named `name`.
    fn part(name: &str) -> StoredCopyFile {
        StoredCopyFile {
            key: format!("Book/{name}"),
            name: name.to_owned(),
            role: FileRole::Part,
            track: None,
            content_type: None,
            bitrate_kbps: None,
            lossless: false,
            source_store: None,
            streams: Vec::new(),
        }
    }

    #[test]
    fn parts_numbered_past_nine_without_padding_are_in_doubt() {
        let files: Vec<StoredCopyFile> = [
            "Book — Part 1.m4b",
            "Book — Part 10.m4b",
            "Book — Part 2.m4b",
        ]
        .into_iter()
        .map(part)
        .collect();
        assert!(!playing_order_is_certain(&files));
    }

    #[test]
    fn padded_or_single_digit_parts_keep_their_order() {
        let padded: Vec<StoredCopyFile> = (1..=12)
            .map(|n| part(&format!("Book-p{n:03}.m4b")))
            .collect();
        assert!(playing_order_is_certain(&padded));
        let short: Vec<StoredCopyFile> = (1..=9)
            .map(|n| part(&format!("Book — Part {n}.m4b")))
            .collect();
        assert!(playing_order_is_certain(&short));
        assert!(playing_order_is_certain(&[]));
    }

    #[test]
    fn parts_without_numbers_are_in_doubt() {
        let files: Vec<StoredCopyFile> = ["Book — Alpha.m4b", "Book — Zebra.m4b"]
            .into_iter()
            .map(part)
            .collect();
        assert!(!playing_order_is_certain(&files));
    }

    #[test]
    fn a_name_follows_another_only_by_a_number() {
        assert!(numbered_before("a2", "a10"));
        assert!(numbered_before("a-p009", "a-p010"));
        assert!(!numbered_before("a010", "a9"));
        assert!(!numbered_before("a01", "a1"), "the same number");
        assert!(!numbered_before("a1", "a1x"), "differ after the number");
        assert!(!numbered_before("a", "b"), "differ in text");
        assert!(!numbered_before("a1", "b2"), "text decides first");
    }
}
