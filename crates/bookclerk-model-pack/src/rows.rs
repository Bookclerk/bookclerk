//! Row packs: the rows of a model's token tables for a set of token ids.
//!
//! A row pack is one little-endian file:
//!
//! | Bytes | Field |
//! | --- | --- |
//! | 8 | [`ROWS_MAGIC`] |
//! | 4 | `count`: rows in the pack, at most [`MAX_ROWS`] |
//! | 4 | `row_bytes`: bytes per row, 1 to [`MAX_ROW_BYTES`] |
//! | 4 × `count` | token ids, strictly ascending |
//! | `row_bytes` × `count` | rows, in the order of the ids |
//!
//! One row is the token's row of every table the model description lists,
//! concatenated in that order (see [`crate::PackManifest::row_bytes`]).

use crate::PackError;

/// First eight bytes of every row pack.
pub const ROWS_MAGIC: [u8; 8] = *b"BCROWS1\0";

/// Bytes before the token ids: the magic and the two counts.
pub const ROWS_HEADER_BYTES: usize = 16;

/// Most rows one pack holds. Vocabularies stay well under this (bekko-a8m
/// has 256,000 tokens).
pub const MAX_ROWS: usize = 4_000_000;

/// Most bytes one row has (bekko-a8m's is 388, Harrier's 410).
pub const MAX_ROW_BYTES: usize = 64 * 1024;

/// Bytes one token id takes in a pack.
const ID_BYTES: usize = 4;

/// Where a row pack keeps each token's row: its checked header and id
/// column, without the rows.
///
/// The rows are most of a pack (100 MB of bekko-a8m's), and a text needs a
/// few hundred of them, so the reader keeps only this index in memory and
/// reads a row from the file when a text needs it. Reading a pack takes two
/// steps: [`RowIndex::head_bytes`] says how much of the file comes before
/// the rows, and [`RowIndex::parse`] checks that part against the file's
/// length. Afterwards [`RowIndex::offset`] is a binary search that cannot
/// fail on the pack's content.
#[derive(Clone, PartialEq, Eq)]
pub struct RowIndex {
    /// Token ids in the pack, strictly ascending; a row's position is its
    /// id's position here.
    ids: Vec<u32>,
    /// Bytes per row; never zero.
    row_bytes: usize,
}

impl std::fmt::Debug for RowIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RowIndex")
            .field("count", &self.ids.len())
            .field("row_bytes", &self.row_bytes)
            .finish_non_exhaustive()
    }
}

/// Reads the little-endian `u32` at `offset`, or `None` past the end.
fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(ID_BYTES)?;
    let field: [u8; ID_BYTES] = bytes.get(offset..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(field))
}

/// Checks a pack's header and gives its row count.
fn header(bytes: &[u8], row_bytes: usize) -> Result<usize, PackError> {
    if bytes.len() < ROWS_HEADER_BYTES {
        return Err(PackError::RowsTruncated);
    }
    if !bytes.starts_with(&ROWS_MAGIC) {
        return Err(PackError::RowsMagic);
    }
    let field = |offset| {
        u32_at(bytes, offset)
            .and_then(|value| usize::try_from(value).ok())
            .ok_or(PackError::RowsTruncated)
    };
    let (count, found) = (field(8)?, field(12)?);
    if count > MAX_ROWS || found == 0 || found > MAX_ROW_BYTES {
        return Err(PackError::RowsTooLarge);
    }
    if found != row_bytes {
        return Err(PackError::RowsWidth {
            expected: row_bytes,
            found,
        });
    }
    Ok(count)
}

/// Bytes before the rows of a pack of `count` rows; `count` is at most
/// [`MAX_ROWS`], so this stays far below overflow on every platform.
fn head_len(count: usize) -> usize {
    ROWS_HEADER_BYTES + count * ID_BYTES
}

impl RowIndex {
    /// Bytes at the start of a pack that [`RowIndex::parse`] needs: the
    /// header and the token ids.
    ///
    /// # Arguments
    ///
    /// * `start` - The file's first [`ROWS_HEADER_BYTES`] bytes, or more.
    /// * `row_bytes` - Bytes per row the model's tables add up to.
    ///
    /// # Returns
    ///
    /// At most 16 MB, whatever the header says.
    ///
    /// # Errors
    ///
    /// The first rule of the header's layout the file breaks; see
    /// [`PackError`].
    pub fn head_bytes(start: &[u8], row_bytes: usize) -> Result<usize, PackError> {
        header(start, row_bytes).map(head_len)
    }

    /// Checks everything in a pack but the rows themselves.
    ///
    /// # Arguments
    ///
    /// * `head` - The start of the file, [`RowIndex::head_bytes`] long;
    ///   anything after that is not read.
    /// * `file_bytes` - Length of the whole file.
    /// * `row_bytes` - Bytes per row the model's tables add up to.
    ///
    /// # Errors
    ///
    /// The first rule of the layout the file breaks; see [`PackError`].
    pub fn parse(head: &[u8], file_bytes: u64, row_bytes: usize) -> Result<Self, PackError> {
        let count = header(head, row_bytes)?;
        let head_bytes = head_len(count);
        let expected_len = count
            .checked_mul(row_bytes)
            .and_then(|rows| rows.checked_add(head_bytes))
            .ok_or(PackError::RowsTooLarge)?;
        if u64::try_from(expected_len) != Ok(file_bytes) {
            return Err(PackError::RowsLength);
        }
        let column = head
            .get(ROWS_HEADER_BYTES..head_bytes)
            .ok_or(PackError::RowsTruncated)?;
        let ids: Vec<u32> = column
            .as_chunks::<ID_BYTES>()
            .0
            .iter()
            .map(|id| u32::from_le_bytes(*id))
            .collect();
        if !ids.is_sorted_by(|before, after| before < after) {
            return Err(PackError::RowsOrder);
        }
        Ok(Self { ids, row_bytes })
    }

    /// Rows in the pack.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// Whether the pack has no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// Bytes per row.
    #[must_use]
    pub fn row_bytes(&self) -> usize {
        self.row_bytes
    }

    /// The token ids in the pack, ascending.
    #[must_use]
    pub fn ids(&self) -> &[u32] {
        &self.ids
    }

    /// Where the row of token `id` starts in the file.
    ///
    /// # Arguments
    ///
    /// * `id` - A token id of the model's vocabulary.
    ///
    /// # Returns
    ///
    /// The offset of the row's [`RowIndex::row_bytes`] bytes from the start
    /// of the file, or `None` when the pack does not hold the token.
    #[must_use]
    pub fn offset(&self, id: u32) -> Option<u64> {
        let position = self.ids.binary_search(&id).ok()?;
        let offset = head_len(self.ids.len()).checked_add(position.checked_mul(self.row_bytes)?)?;
        u64::try_from(offset).ok()
    }
}

/// Writes a row pack.
///
/// # Arguments
///
/// * `row_bytes` - Bytes per row.
/// * `rows` - Token id and row, in strictly ascending id order.
///
/// # Returns
///
/// The file, which [`RowIndex::parse`] accepts.
///
/// # Errors
///
/// [`PackError::RowsTooLarge`] over the limits, [`PackError::RowsOrder`]
/// when the ids do not ascend, and [`PackError::RowsWidth`] for a row of
/// another length.
pub fn encode_rows(row_bytes: usize, rows: &[(u32, &[u8])]) -> Result<Vec<u8>, PackError> {
    if rows.len() > MAX_ROWS || row_bytes == 0 || row_bytes > MAX_ROW_BYTES {
        return Err(PackError::RowsTooLarge);
    }
    let count = u32::try_from(rows.len()).map_err(|_| PackError::RowsTooLarge)?;
    let width = u32::try_from(row_bytes).map_err(|_| PackError::RowsTooLarge)?;
    let mut out =
        Vec::with_capacity(ROWS_HEADER_BYTES + rows.len() * (ID_BYTES.saturating_add(row_bytes)));
    out.extend_from_slice(&ROWS_MAGIC);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    let mut previous: Option<u32> = None;
    for (id, row) in rows {
        if previous.is_some_and(|before| before >= *id) {
            return Err(PackError::RowsOrder);
        }
        if row.len() != row_bytes {
            return Err(PackError::RowsWidth {
                expected: row_bytes,
                found: row.len(),
            });
        }
        previous = Some(*id);
        out.extend_from_slice(&id.to_le_bytes());
    }
    for (_, row) in rows {
        out.extend_from_slice(row);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A three-row pack of two-byte rows.
    fn sample() -> Vec<u8> {
        encode_rows(
            2,
            &[
                (3, &[30, 31][..]),
                (7, &[70, 71][..]),
                (900_000, &[9, 0][..]),
            ],
        )
        .expect("encode")
    }

    /// Reads a whole pack the way a file reader does: header, index, rows.
    fn parse(bytes: &[u8], row_bytes: usize) -> Result<RowIndex, PackError> {
        let head = RowIndex::head_bytes(bytes, row_bytes)?;
        let file_bytes = u64::try_from(bytes.len()).expect("length");
        RowIndex::parse(&bytes[..head.min(bytes.len())], file_bytes, row_bytes)
    }

    /// The bytes `pack` places token `id`'s row at.
    fn row<'a>(pack: &RowIndex, bytes: &'a [u8], id: u32) -> Option<&'a [u8]> {
        let start = usize::try_from(pack.offset(id)?).expect("offset");
        bytes.get(start..start + pack.row_bytes())
    }

    #[test]
    fn a_written_pack_reads_back_row_for_row() {
        let bytes = sample();
        let pack = parse(&bytes, 2).expect("parse");
        assert_eq!(pack.len(), 3);
        assert!(!pack.is_empty());
        assert_eq!(pack.row_bytes(), 2);
        assert_eq!(pack.ids(), [3, 7, 900_000]);
        assert_eq!(row(&pack, &bytes, 3), Some(&[30, 31][..]));
        assert_eq!(row(&pack, &bytes, 7), Some(&[70, 71][..]));
        assert_eq!(row(&pack, &bytes, 900_000), Some(&[9, 0][..]));
        for missing in [0, 4, 8, u32::MAX] {
            assert_eq!(pack.offset(missing), None);
        }
        assert!(format!("{pack:?}").contains("count: 3"));
    }

    #[test]
    fn an_empty_pack_is_valid_and_holds_nothing() {
        let pack = parse(&encode_rows(5, &[]).expect("encode"), 5).expect("parse");
        assert!(pack.is_empty());
        assert_eq!(pack.offset(0), None);
    }

    #[test]
    fn every_broken_layout_rule_is_refused() {
        assert_eq!(parse(&[0; 15], 2).unwrap_err(), PackError::RowsTruncated);
        let mut bad_magic = sample();
        bad_magic[0] = b'X';
        assert_eq!(parse(&bad_magic, 2).unwrap_err(), PackError::RowsMagic);
        assert_eq!(
            parse(&sample(), 3).unwrap_err(),
            PackError::RowsWidth {
                expected: 3,
                found: 2
            }
        );
        let mut short = sample();
        short.pop();
        assert_eq!(parse(&short, 2).unwrap_err(), PackError::RowsLength);
        let mut long = sample();
        long.push(0);
        assert_eq!(parse(&long, 2).unwrap_err(), PackError::RowsLength);
        // The ids cut off, though the stated file length is right.
        let whole = sample();
        let file_bytes = u64::try_from(whole.len()).expect("length");
        assert_eq!(
            RowIndex::parse(&whole[..20], file_bytes, 2).unwrap_err(),
            PackError::RowsTruncated
        );
        let mut unordered = sample();
        unordered[ROWS_HEADER_BYTES..ROWS_HEADER_BYTES + 4].copy_from_slice(&7u32.to_le_bytes());
        assert_eq!(parse(&unordered, 2).unwrap_err(), PackError::RowsOrder);
        let mut zero_width = sample();
        zero_width[12..16].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(parse(&zero_width, 0).unwrap_err(), PackError::RowsTooLarge);
        let mut huge = sample();
        huge[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse(&huge, 2).unwrap_err(), PackError::RowsTooLarge);
    }

    #[test]
    fn the_writer_refuses_what_the_reader_would() {
        assert_eq!(encode_rows(0, &[]).unwrap_err(), PackError::RowsTooLarge);
        assert_eq!(
            encode_rows(MAX_ROW_BYTES + 1, &[]).unwrap_err(),
            PackError::RowsTooLarge
        );
        assert_eq!(
            encode_rows(1, &[(2, &[0][..]), (2, &[0][..])]).unwrap_err(),
            PackError::RowsOrder
        );
        assert_eq!(
            encode_rows(2, &[(2, &[0][..])]).unwrap_err(),
            PackError::RowsWidth {
                expected: 2,
                found: 1
            }
        );
    }
}
