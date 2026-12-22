//! Row packs left on disk: a row is read when a text needs it.
//!
//! A published pack holds a row for every token of the vocabulary, 100 MB
//! of them, and a text uses a few hundred. [`RowFile`] keeps the pack's id
//! column in memory (4 bytes a token) and reads each row from the file at
//! the offset the index gives.
//!
//! The rows are read with positioned reads rather than mapped into memory.
//! A mapping brings in the pages around each one touched, which measured
//! as nearly the whole file, and needs unsafe code.

use std::fs::File;
use std::path::Path;

use bookclerk_model_pack::{reader_matches, PackError, PackFile, RowIndex, ROWS_HEADER_BYTES};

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
    /// Where each token's row is.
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
    /// Opens a listed row pack and checks it: its length and SHA-256
    /// against the model description, read in pieces, then its layout.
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
    pub fn open(dir: &Path, listed: &PackFile, row_bytes: usize) -> Result<Self, ModelError> {
        let name = listed.file.as_str();
        let io = |err: std::io::Error| ModelError::Io {
            file: name.to_owned(),
            reason: err.to_string(),
        };
        let file = File::open(dir.join(name)).map_err(io)?;
        if !reader_matches(&file, listed.bytes, &listed.sha256) {
            return Err(PackError::FileMismatch(name.to_owned()).into());
        }
        // The same open file is read from here on, so what was hashed is
        // what is used even when another file takes its name.
        let mut start = [0u8; ROWS_HEADER_BYTES];
        read_exact_at(&file, &mut start, 0).map_err(io)?;
        let mut head = vec![0u8; RowIndex::head_bytes(&start, row_bytes)?];
        read_exact_at(&file, &mut head, 0).map_err(io)?;
        let index = RowIndex::parse(&head, listed.bytes, row_bytes)?;
        Ok(Self {
            file,
            name: name.to_owned(),
            index,
        })
    }

    /// Where the row of token `id` starts, or `None` when the pack does not
    /// hold the token. Reads nothing from disk.
    #[must_use]
    pub fn offset(&self, id: u32) -> Option<u64> {
        self.index.offset(id)
    }

    /// Reads one row.
    ///
    /// # Arguments
    ///
    /// * `offset` - What [`RowFile::offset`] gave for the token.
    /// * `row` - Takes the row; as long as the model's rows.
    ///
    /// # Errors
    ///
    /// [`ModelError::Io`] when the file cannot be read or ends early.
    pub fn read(&self, offset: u64, row: &mut [u8]) -> Result<(), ModelError> {
        read_exact_at(&self.file, row, offset).map_err(|err| ModelError::Io {
            file: self.name.clone(),
            reason: err.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_model_pack::{encode_rows, PackFileName};

    /// Writes `bytes` as `base.rows` and describes them.
    fn written(dir: &Path, bytes: &[u8]) -> PackFile {
        std::fs::write(dir.join("base.rows"), bytes).unwrap();
        PackFile::describe(
            PackFileName::try_from("base.rows".to_owned()).unwrap(),
            bytes,
        )
    }

    /// The row of token `id`, two bytes wide.
    fn row(pack: &RowFile, id: u32) -> Option<[u8; 2]> {
        let mut row = [0u8; 2];
        pack.read(pack.offset(id)?, &mut row).unwrap();
        Some(row)
    }

    #[test]
    fn rows_are_read_from_the_file_that_was_checked() {
        let dir = tempfile::tempdir().unwrap();
        let pack = encode_rows(2, &[(3, &[30, 31][..]), (9, &[90, 91][..])]).unwrap();
        let listed = written(dir.path(), &pack);
        let rows = RowFile::open(dir.path(), &listed, 2).unwrap();
        assert_eq!(row(&rows, 9), Some([90, 91]));
        assert_eq!(row(&rows, 3), Some([30, 31]));
        assert_eq!(row(&rows, 4), None);

        // Another file takes the name, as when a model is replaced: the
        // rows still come from the one that was checked. Windows refuses
        // the rename while the pack is open, which keeps the rows too.
        std::fs::write(dir.path().join("next"), b"another file").unwrap();
        let _ = std::fs::rename(dir.path().join("next"), dir.path().join("base.rows"));
        assert_eq!(row(&rows, 9), Some([90, 91]));
    }

    #[test]
    fn a_file_that_is_not_the_listed_pack_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let pack = encode_rows(2, &[(3, &[30, 31][..])]).unwrap();
        let listed = written(dir.path(), &pack);
        let mut changed = pack.clone();
        *changed.last_mut().unwrap() ^= 1;
        written(dir.path(), &changed);
        assert_eq!(
            RowFile::open(dir.path(), &listed, 2).unwrap_err(),
            ModelError::Pack(PackError::FileMismatch("base.rows".into()))
        );

        // The listed file, but not a row pack of this model.
        let listed = written(dir.path(), &pack);
        assert!(matches!(
            RowFile::open(dir.path(), &listed, 3).unwrap_err(),
            ModelError::Pack(PackError::RowsWidth { .. })
        ));
        let listed = written(dir.path(), b"not a row pack at all");
        assert_eq!(
            RowFile::open(dir.path(), &listed, 2).unwrap_err(),
            ModelError::Pack(PackError::RowsMagic)
        );
        // Shorter than a header.
        let listed = written(dir.path(), b"BCROWS1");
        assert!(matches!(
            RowFile::open(dir.path(), &listed, 2).unwrap_err(),
            ModelError::Io { .. }
        ));
        std::fs::remove_file(dir.path().join("base.rows")).unwrap();
        assert!(matches!(
            RowFile::open(dir.path(), &listed, 2).unwrap_err(),
            ModelError::Io { .. }
        ));
    }

    #[test]
    fn a_pack_cut_short_after_the_check_is_an_error_not_a_wrong_row() {
        let dir = tempfile::tempdir().unwrap();
        let pack = encode_rows(2, &[(3, &[30, 31][..]), (9, &[90, 91][..])]).unwrap();
        let listed = written(dir.path(), &pack);
        let rows = RowFile::open(dir.path(), &listed, 2).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join("base.rows"))
            .unwrap()
            .set_len(listed.bytes - 1)
            .unwrap();
        let mut row = [0u8; 2];
        let err = rows.read(rows.offset(9).unwrap(), &mut row).unwrap_err();
        assert!(matches!(&err, ModelError::Io { file, .. } if file == "base.rows"));
    }
}
