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
//! | 32 × blocks | SHA-256 of each block |
//! | `row_bytes` × `count` | rows, in the order of the ids |
//!
//! One row is the token's row of every table the model description lists,
//! concatenated in that order (see [`crate::PackManifest::row_bytes`]).
//!
//! The rows are divided into **blocks** of whole rows: as many as fit in
//! [`BLOCK_BYTES`], or one row when a row is longer than that. The last
//! block may be shorter. Everything before the rows is the pack's **head**.
//! The model description has a digest of the head, and the head has a digest
//! of every block, so a reader can check the few rows a text needs without
//! hashing the whole file.

use sha2::Digest;

use crate::PackError;

/// First eight bytes of every row pack.
pub const ROWS_MAGIC: [u8; 8] = *b"BCROWS2\0";

/// Bytes before the token ids: the magic and the two counts.
pub const ROWS_HEADER_BYTES: usize = 16;

/// Most rows one pack holds. Vocabularies stay well under this (bekko-a8m
/// has 256,000 tokens).
pub const MAX_ROWS: usize = 4_000_000;

/// Most bytes one row has (bekko-a8m's is 388).
pub const MAX_ROW_BYTES: usize = 64 * 1024;

/// Most bytes one block of rows has, unless a single row is longer.
///
/// Reading one row reads and hashes its whole block, so a block is about
/// the size a disk reads at once.
pub const BLOCK_BYTES: usize = 4096;

/// Bytes of one block's digest.
const DIGEST_BYTES: usize = 32;

/// Bytes one token id takes in a pack.
const ID_BYTES: usize = 4;

/// Where a row pack keeps each token's row: its checked head, without the
/// rows.
///
/// The rows are most of a pack (100 MB of bekko-a8m's), and a text needs a
/// few hundred of them, so the reader keeps only this index in memory and
/// reads a block from the file when a text needs a row of it. Reading a
/// pack takes three steps:
///
/// 1. [`RowIndex::head_bytes`] says how much of the file is the head.
/// 2. [`crate::RowPackSpec::index`] checks the head against the model
///    description and gives this index.
/// 3. [`RowIndex::locate`] says which block holds a token's row, and
///    [`RowIndex::check_block`] checks that block after it is read.
#[derive(Clone, PartialEq, Eq)]
pub struct RowIndex {
    /// Token ids in the pack, strictly ascending; a row's position is its
    /// id's position here.
    ids: Vec<u32>,
    /// SHA-256 of each block, in file order.
    blocks: Vec<[u8; DIGEST_BYTES]>,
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

/// Where one token's row is: the block to read and the row's place in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowPlace {
    /// Number of the block in the pack, from 0.
    pub block: usize,
    /// Where the block starts, in bytes from the start of the file.
    pub offset: u64,
    /// Bytes in the block.
    pub bytes: usize,
    /// Where the row starts, in bytes from the start of the block.
    pub row_start: usize,
}

/// Reads the little-endian `u32` at `offset`, or `None` past the end.
fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(ID_BYTES)?;
    let field: [u8; ID_BYTES] = bytes.get(offset..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(field))
}

/// Lengths of a pack's parts, from its checked header.
#[derive(Clone, Copy)]
struct Shape {
    /// Rows in the pack.
    count: usize,
    /// Bytes before the rows.
    head_bytes: usize,
}

/// Rows in every block but the last.
fn rows_per_block(row_bytes: usize) -> usize {
    BLOCK_BYTES.checked_div(row_bytes).unwrap_or(0).max(1)
}

/// Bytes before the rows of a pack of `count` rows, or `None` on overflow.
fn head_len(count: usize, row_bytes: usize) -> Option<usize> {
    let digests = count
        .div_ceil(rows_per_block(row_bytes))
        .checked_mul(DIGEST_BYTES)?;
    count
        .checked_mul(ID_BYTES)?
        .checked_add(digests)?
        .checked_add(ROWS_HEADER_BYTES)
}

/// Checks a pack's header against the file's length and the row length.
fn shape(bytes: &[u8], file_bytes: u64, row_bytes: usize) -> Result<Shape, PackError> {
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
    let head_bytes = head_len(count, row_bytes).ok_or(PackError::RowsTooLarge)?;
    let whole = count
        .checked_mul(row_bytes)
        .and_then(|rows| rows.checked_add(head_bytes))
        .ok_or(PackError::RowsTooLarge)?;
    if u64::try_from(whole) != Ok(file_bytes) {
        return Err(PackError::RowsLength);
    }
    Ok(Shape { count, head_bytes })
}

impl RowIndex {
    /// Bytes at the start of a pack that [`RowIndex::parse`] needs: the
    /// header, the token ids and the block digests.
    ///
    /// # Arguments
    ///
    /// * `start` - The file's first [`ROWS_HEADER_BYTES`] bytes, or more.
    /// * `file_bytes` - Length of the whole file.
    /// * `row_bytes` - Bytes per row the model's tables add up to.
    ///
    /// # Returns
    ///
    /// At most `file_bytes`, whatever the header says.
    ///
    /// # Errors
    ///
    /// The first rule of the header's layout the file breaks; see
    /// [`PackError`].
    pub fn head_bytes(start: &[u8], file_bytes: u64, row_bytes: usize) -> Result<usize, PackError> {
        shape(start, file_bytes, row_bytes).map(|shape| shape.head_bytes)
    }

    /// Checks everything in a pack but the rows themselves.
    ///
    /// This checks the layout only. [`crate::RowPackSpec::index`] also
    /// checks that the head is the one the model description lists.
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
        let Shape { count, head_bytes } = shape(head, file_bytes, row_bytes)?;
        let (ids, digests) = head
            .get(ROWS_HEADER_BYTES..head_bytes)
            .and_then(|columns| columns.split_at_checked(count.checked_mul(ID_BYTES)?))
            .ok_or(PackError::RowsTruncated)?;
        let ids: Vec<u32> = ids
            .as_chunks::<ID_BYTES>()
            .0
            .iter()
            .map(|id| u32::from_le_bytes(*id))
            .collect();
        if !ids.is_sorted_by(|before, after| before < after) {
            return Err(PackError::RowsOrder);
        }
        Ok(Self {
            ids,
            blocks: digests.as_chunks::<DIGEST_BYTES>().0.to_vec(),
            row_bytes,
        })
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

    /// Where the row of token `id` is.
    ///
    /// # Arguments
    ///
    /// * `id` - A token id of the model's vocabulary.
    ///
    /// # Returns
    ///
    /// The block that holds the row and the row's place in it, or `None`
    /// when the pack does not hold the token.
    #[must_use]
    pub fn locate(&self, id: u32) -> Option<RowPlace> {
        let position = self.ids.binary_search(&id).ok()?;
        let per_block = rows_per_block(self.row_bytes);
        let block = position / per_block;
        let first = block.checked_mul(per_block)?;
        let rows = self.ids.len().checked_sub(first)?.min(per_block);
        let offset = head_len(self.ids.len(), self.row_bytes)?
            .checked_add(first.checked_mul(self.row_bytes)?)?;
        Some(RowPlace {
            block,
            offset: u64::try_from(offset).ok()?,
            bytes: rows.checked_mul(self.row_bytes)?,
            row_start: (position % per_block).checked_mul(self.row_bytes)?,
        })
    }

    /// Checks a block read from the file against the head.
    ///
    /// # Arguments
    ///
    /// * `block` - [`RowPlace::block`] of the block.
    /// * `bytes` - The [`RowPlace::bytes`] bytes at [`RowPlace::offset`].
    ///
    /// # Errors
    ///
    /// [`PackError::RowsBlock`] when they are not the bytes the pack was
    /// written with, or the pack has no such block.
    pub fn check_block(&self, block: usize, bytes: &[u8]) -> Result<(), PackError> {
        let digest: [u8; DIGEST_BYTES] = sha2::Sha256::digest(bytes).into();
        if self.blocks.get(block) == Some(&digest) {
            Ok(())
        } else {
            Err(PackError::RowsBlock(block))
        }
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
    if !rows.is_sorted_by(|before, after| before.0 < after.0) {
        return Err(PackError::RowsOrder);
    }
    if let Some((_, row)) = rows.iter().find(|(_, row)| row.len() != row_bytes) {
        return Err(PackError::RowsWidth {
            expected: row_bytes,
            found: row.len(),
        });
    }
    let mut out = Vec::new();
    out.extend_from_slice(&ROWS_MAGIC);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    for (id, _) in rows {
        out.extend_from_slice(&id.to_le_bytes());
    }
    for block in rows.chunks(rows_per_block(row_bytes)) {
        let mut hasher = sha2::Sha256::new();
        for (_, row) in block {
            hasher.update(row);
        }
        out.extend_from_slice(&hasher.finalize());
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

    /// Reads a whole pack the way a file reader does: header, then head.
    fn parse(bytes: &[u8], row_bytes: usize) -> Result<RowIndex, PackError> {
        let file_bytes = u64::try_from(bytes.len()).expect("length");
        let head = RowIndex::head_bytes(bytes, file_bytes, row_bytes)?;
        RowIndex::parse(&bytes[..head], file_bytes, row_bytes)
    }

    /// The bytes `pack` places token `id`'s row at, after its block checks.
    fn row<'a>(pack: &RowIndex, bytes: &'a [u8], id: u32) -> Option<&'a [u8]> {
        let place = pack.locate(id)?;
        let start = usize::try_from(place.offset).expect("offset");
        let block = &bytes[start..start + place.bytes];
        pack.check_block(place.block, block).expect("block");
        block.get(place.row_start..place.row_start + pack.row_bytes())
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
            assert_eq!(pack.locate(missing), None);
        }
        assert!(format!("{pack:?}").contains("count: 3"));
    }

    #[test]
    fn rows_fall_into_blocks_of_whole_rows() {
        // Three rows of 1,500 bytes: two fit in a block of 4,096.
        let rows: Vec<Vec<u8>> = (0u8..3).map(|n| vec![n; 1500]).collect();
        let listed: Vec<(u32, &[u8])> = (10u32..).zip(rows.iter().map(Vec::as_slice)).collect();
        let bytes = encode_rows(1500, &listed).expect("encode");
        let pack = parse(&bytes, 1500).expect("parse");
        let place = |id| pack.locate(id).expect("listed");
        let head = 16 + 3 * 4 + 2 * 32;
        assert_eq!(
            place(11),
            RowPlace {
                block: 0,
                offset: head,
                bytes: 3000,
                row_start: 1500
            }
        );
        assert_eq!(
            place(12),
            RowPlace {
                block: 1,
                offset: head + 3000,
                bytes: 1500,
                row_start: 0
            }
        );
        for (id, wanted) in &listed {
            assert_eq!(row(&pack, &bytes, *id), Some(*wanted));
        }

        // A row longer than a block is a block of its own.
        let long = [vec![1u8; 5000], vec![2u8; 5000]];
        let bytes = encode_rows(5000, &[(1, &long[0]), (2, &long[1])]).expect("encode");
        let pack = parse(&bytes, 5000).expect("parse");
        assert_eq!(pack.locate(2).map(|place| place.block), Some(1));
        assert_eq!(row(&pack, &bytes, 2), Some(long[1].as_slice()));
    }

    #[test]
    fn a_changed_block_is_refused() {
        let bytes = sample();
        let pack = parse(&bytes, 2).expect("parse");
        assert_eq!(pack.check_block(0, &[30, 31, 70, 71, 9, 0]), Ok(()));
        for wrong in [
            &[30, 31, 70, 71, 9, 1][..],
            &[30, 31, 70, 71, 9],
            &[30, 31, 70, 71, 9, 0, 0],
            &[],
        ] {
            assert_eq!(pack.check_block(0, wrong), Err(PackError::RowsBlock(0)));
        }
        assert_eq!(
            pack.check_block(1, &[30, 31, 70, 71, 9, 0]),
            Err(PackError::RowsBlock(1))
        );
    }

    #[test]
    fn an_empty_pack_is_valid_and_holds_nothing() {
        let pack = parse(&encode_rows(5, &[]).expect("encode"), 5).expect("parse");
        assert!(pack.is_empty());
        assert_eq!(pack.locate(0), None);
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
        // The ids or the digests cut off, though the stated file length is right.
        let whole = sample();
        let file_bytes = u64::try_from(whole.len()).expect("length");
        for cut in [20, 16 + 12 + 31] {
            assert_eq!(
                RowIndex::parse(&whole[..cut], file_bytes, 2).unwrap_err(),
                PackError::RowsTruncated
            );
        }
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
