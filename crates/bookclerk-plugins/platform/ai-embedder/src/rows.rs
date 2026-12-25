//! Row packs left on disk: a row is read when a text needs it.
//!
//! A published pack holds a row for every token of the vocabulary, 100 MB
//! of them, and a text uses a few hundred. [`RowFile`] checks and keeps the
//! pack's head in memory (about 7 bytes a token) and reads the block of rows
//! that holds a token's when a text needs it, checking the block against its
//! digest in the head. So a changed file is noticed without reading all of
//! it first.
//!
//! The rows are read with positioned reads rather than mapped into memory.
//! A mapping brings in the pages around each one touched, which measured
//! as nearly the whole file, and needs unsafe code.

use std::fs::File;
use std::path::Path;

use bookclerk_model_pack::{PackError, RowIndex, RowPackSpec, RowPlace, ROWS_HEADER_BYTES};

use crate::model::ModelError;

/// A checked row pack whose rows stay on disk.
///
/// The file stays open while the model is loaded, so a model that replaces
/// this one on disk (a rename, never a write into the file) does not change
/// the rows read here.
#[derive(Debug)]
pub struct RowFile {
    /// The pack.
    file: File,
    /// Its name in the model directory, for errors.
    name: String,
    /// Where each token's row is, and each block's digest.
    index: RowIndex,
}

/// Fills `buffer` from `offset` of `file`, wherever its cursor is.
#[cfg(unix)]
fn read_exact_at(file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buffer, offset)
}

/// Fills `buffer` from `offset` of `file`, wherever its cursor is.
#[cfg(windows)]
fn read_exact_at(file: &File, mut buffer: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    while !buffer.is_empty() {
        let read = match std::os::windows::fs::FileExt::seek_read(file, buffer, offset) {
            Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            Ok(read) => read,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        buffer = buffer.get_mut(read..).unwrap_or_default();
        offset = offset.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
    }
    Ok(())
}

impl RowFile {
    /// Opens a listed row pack and checks its length and its head against
    /// the model description. The rows are checked when they are read.
    ///
    /// # Arguments
    ///
    /// * `dir` - The model directory.
    /// * `listed` - The pack's entry in the model description.
    /// * `row_bytes` - Bytes per row the model's tables add up to.
    ///
    /// # Errors
    ///
    /// [`ModelError::Io`] when the file cannot be read, and
    /// [`ModelError::Pack`] when it is not the file listed or not a row
    /// pack of this model.
    pub fn open(dir: &Path, listed: &RowPackSpec, row_bytes: usize) -> Result<Self, ModelError> {
        let name = listed.pack.file.as_str();
        let io = |err: std::io::Error| ModelError::Io {
            file: name.to_owned(),
            reason: err.to_string(),
        };
        let file = File::open(dir.join(name)).map_err(io)?;
        if file.metadata().map_err(io)?.len() != listed.pack.bytes {
            return Err(PackError::FileMismatch(name.to_owned()).into());
        }
        let mut start = [0u8; ROWS_HEADER_BYTES];
        read_exact_at(&file, &mut start, 0).map_err(io)?;
        let mut head = vec![0u8; RowIndex::head_bytes(&start, listed.pack.bytes, row_bytes)?];
        read_exact_at(&file, &mut head, 0).map_err(io)?;
        let index = listed.index(&head, row_bytes)?;
        Ok(Self {
            file,
            name: name.to_owned(),
            index,
        })
    }

    /// Where the row of token `id` is, or `None` when the pack does not hold
    /// the token. Reads nothing from disk.
    #[must_use]
    pub fn locate(&self, id: u32) -> Option<RowPlace> {
        self.index.locate(id)
    }

    /// Reads and checks the block that holds a row.
    ///
    /// # Arguments
    ///
    /// * `place` - What [`RowFile::locate`] gave for the token.
    /// * `block` - Takes the block's bytes in place of what it held; the row
    ///   starts at [`RowPlace::row_start`].
    ///
    /// # Errors
    ///
    /// [`ModelError::Io`] when the file cannot be read or ends early, and
    /// [`ModelError::Damaged`] when the block is not the one the pack was
    /// written with.
    pub fn read_block(&self, place: &RowPlace, block: &mut Vec<u8>) -> Result<(), ModelError> {
        block.resize(place.bytes, 0);
        read_exact_at(&self.file, block, place.offset).map_err(|err| ModelError::Io {
            file: self.name.clone(),
            reason: err.to_string(),
        })?;
        self.index
            .check_block(place.block, block)
            .map_err(|_| ModelError::Damaged(self.name.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_model_pack::{encode_rows, PackFile, PackFileName, Sha256Hex};

    /// Two rows of two bytes.
    fn two_rows() -> Vec<u8> {
        encode_rows(2, &[(3, &[30, 31][..]), (9, &[90, 91][..])]).unwrap()
    }

    /// Writes `bytes` as `base.rows` and describes the row pack `pack`.
    fn written(dir: &Path, bytes: &[u8], pack: &[u8]) -> RowPackSpec {
        std::fs::write(dir.join("base.rows"), bytes).unwrap();
        let name = PackFileName::try_from("base.rows".to_owned()).unwrap();
        RowPackSpec::describe(name, pack, 2).unwrap()
    }

    /// The row of token `id`, two bytes wide.
    fn row(pack: &RowFile, id: u32) -> Option<Result<[u8; 2], ModelError>> {
        let place = pack.locate(id)?;
        let mut block = vec![7; 9];
        Some(
            pack.read_block(&place, &mut block)
                .map(|()| [block[place.row_start], block[place.row_start + 1]]),
        )
    }

    #[test]
    fn rows_are_read_from_the_file_that_was_opened() {
        let dir = tempfile::tempdir().unwrap();
        let pack = two_rows();
        let listed = written(dir.path(), &pack, &pack);
        let rows = RowFile::open(dir.path(), &listed, 2).unwrap();
        assert_eq!(row(&rows, 9), Some(Ok([90, 91])));
        assert_eq!(row(&rows, 3), Some(Ok([30, 31])));
        assert_eq!(row(&rows, 4), None);

        // Another file takes the name, as when a model is replaced: the
        // rows still come from the one that was opened. Windows refuses
        // the rename while the pack is open, which keeps the rows too.
        std::fs::write(dir.path().join("next"), b"another file").unwrap();
        let _ = std::fs::rename(dir.path().join("next"), dir.path().join("base.rows"));
        assert_eq!(row(&rows, 9), Some(Ok([90, 91])));
    }

    #[test]
    fn a_file_that_is_not_the_listed_pack_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let pack = two_rows();
        let open = |listed: &RowPackSpec, width| RowFile::open(dir.path(), listed, width);
        // Another token id: the head is not the one listed.
        let mut changed = pack.clone();
        changed[ROWS_HEADER_BYTES] ^= 1;
        let listed = written(dir.path(), &changed, &pack);
        assert_eq!(
            open(&listed, 2).unwrap_err(),
            ModelError::Pack(PackError::RowsHead("base.rows".into()))
        );
        // Another length.
        let listed = written(dir.path(), &pack[..pack.len() - 1], &pack);
        assert_eq!(
            open(&listed, 2).unwrap_err(),
            ModelError::Pack(PackError::FileMismatch("base.rows".into()))
        );
        // The listed file, but not of this model.
        let listed = written(dir.path(), &pack, &pack);
        assert!(matches!(
            open(&listed, 3).unwrap_err(),
            ModelError::Pack(PackError::RowsWidth { .. })
        ));
        // Listed, but not a row pack, or shorter than a header.
        for (bytes, short) in [(&b"not a row pack at all"[..], false), (b"BCROWS2", true)] {
            std::fs::write(dir.path().join("base.rows"), bytes).unwrap();
            let name = PackFileName::try_from("base.rows".to_owned()).unwrap();
            let listed = RowPackSpec {
                pack: PackFile::describe(name, bytes),
                head_sha256: Sha256Hex::of(bytes),
            };
            match open(&listed, 2).unwrap_err() {
                ModelError::Io { .. } => assert!(short),
                err => assert_eq!(err, ModelError::Pack(PackError::RowsMagic)),
            }
        }
        std::fs::remove_file(dir.path().join("base.rows")).unwrap();
        assert!(matches!(
            open(&listed, 2).unwrap_err(),
            ModelError::Io { .. }
        ));
    }

    #[test]
    fn a_changed_row_is_an_error_when_it_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let pack = two_rows();
        let mut changed = pack.clone();
        *changed.last_mut().unwrap() ^= 1;
        let listed = written(dir.path(), &changed, &pack);
        let rows = RowFile::open(dir.path(), &listed, 2).unwrap();
        let damaged = ModelError::Damaged("base.rows".into());
        assert_eq!(row(&rows, 9), Some(Err(damaged)));
    }

    #[test]
    fn a_pack_cut_short_after_it_was_opened_is_an_error_not_a_wrong_row() {
        let dir = tempfile::tempdir().unwrap();
        let pack = two_rows();
        let listed = written(dir.path(), &pack, &pack);
        let rows = RowFile::open(dir.path(), &listed, 2).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join("base.rows"))
            .unwrap()
            .set_len(listed.pack.bytes - 1)
            .unwrap();
        let err = row(&rows, 9).unwrap().unwrap_err();
        assert!(matches!(&err, ModelError::Io { file, .. } if file == "base.rows"));
    }
}
