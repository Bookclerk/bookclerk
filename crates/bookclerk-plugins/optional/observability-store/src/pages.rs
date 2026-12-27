//! Checks the page headers of a Parquet file before it is decoded.
//!
//! The Parquet reader reserves each compressed page's declared
//! `uncompressed_page_size` before it reads the page, so a few bytes that
//! declare a 2 GiB page would make it reserve 2 GiB. Files reach the store
//! from its bucket and from other replicas (`extraRows`), so every page
//! header is read here first (sans-IO, over the file's bytes) and a file
//! with a row group whose pages declare more than the caller may hold is
//! refused before the reader runs.
//!
//! The headers must also describe pages the reader can decode in the order
//! they come: a dictionary encoded data page follows its chunk's dictionary
//! page, and a data page's levels are in the encoding the store writes and
//! lie inside the page.
//!
//! What one read decodes is bounded for the file as a whole too, in bytes
//! ([`MAX_FILE_DECODED_BYTES`]) and rows ([`MAX_FILE_ROWS`]): a few bytes
//! can stand for any number of repeated rows, and rows a query then drops
//! never count against what it may hold.
//!
//! Page headers are Thrift structs in the compact protocol; only the three
//! leading `PageHeader` fields (`type`, `uncompressed_page_size` and
//! `compressed_page_size`) and the value counts, encodings and level sizes
//! of the data page headers matter here, and every other field is skipped by its wire
//! type.

use parquet::file::metadata::ParquetMetaData;

use crate::store::MAX_MERGE_DECODED_BYTES;

/// Largest one page may declare decoded, in bytes. The store's own writer
/// keeps pages near 1 MiB; a single long value can make one larger.
pub const MAX_PAGE_BYTES: usize = 16 * 1024 * 1024;

/// Most decoded bytes the checked pages of one file may declare together:
/// twice what the rows of the largest file the store writes take in memory
/// ([`MAX_MERGE_DECODED_BYTES`]), so dictionaries and levels fit as well.
pub const MAX_FILE_DECODED_BYTES: usize = 2 * MAX_MERGE_DECODED_BYTES;

/// Most rows the checked pages of one file may declare together: every row
/// takes at least the eight bytes of its time in memory, so the store never
/// writes a file with more.
pub const MAX_FILE_ROWS: usize = MAX_MERGE_DECODED_BYTES / 8;

/// Deepest nesting of Thrift structs, lists and maps read.
const MAX_DEPTH: usize = 16;

/// `PageHeader.type` of a dictionary page.
const DICTIONARY_PAGE: i32 = 2;

/// `PageHeader.type` of a data page (version 1).
const DATA_PAGE: i32 = 0;

/// `PageHeader.type` of a version 2 data page.
const DATA_PAGE_V2: i32 = 3;

/// `Encoding` of dictionary indexes under its older name.
const PLAIN_DICTIONARY: i32 = 2;

/// `Encoding` of dictionary indexes.
const RLE_DICTIONARY: i32 = 8;

/// `Encoding` of definition and repetition levels, the only one the
/// store's writer uses.
const RLE: i32 = 3;

/// What the page headers of a file declare.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DeclaredPages {
    /// Decoded bytes of every checked page together.
    pub total_bytes: usize,
    /// Decoded bytes of the pages of the largest checked row group: the
    /// reader decodes one row group at a time, so this is what one read
    /// may reserve at once.
    pub row_group_bytes: usize,
    /// Decoded bytes of the dictionary pages of the row group with the
    /// most (0 when none): every row of a batch may repeat the largest
    /// value of each column, so one row can cost up to this much.
    pub dictionary_bytes: usize,
    /// Rows of every checked row group together, each group counted by its
    /// column that declares the most values (no column of the store's
    /// tables repeats within a row).
    pub rows: usize,
}

/// Why a file's pages were refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageError {
    /// A column chunk or page header lies outside the file or does not
    /// parse; names the part.
    Malformed(&'static str),
    /// One page declares this many bytes decoded, more than
    /// [`MAX_PAGE_BYTES`].
    PageTooLarge(usize),
    /// The pages of one row group together declare this many bytes
    /// decoded, more than the caller may hold.
    TooLarge(usize),
    /// The pages of the file together declare more than
    /// [`MAX_FILE_DECODED_BYTES`] or [`MAX_FILE_ROWS`], which no file the
    /// store writes does.
    FileTooLong,
}

impl std::fmt::Display for PageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(part) => write!(f, "the file's page {part} is malformed"),
            Self::PageTooLarge(bytes) => write!(
                f,
                "a page declares {bytes} bytes decoded, more than one page may hold"
            ),
            Self::TooLarge(bytes) => write!(
                f,
                "the pages declare {bytes} bytes decoded, more than this read may hold"
            ),
            Self::FileTooLong => {
                write!(
                    f,
                    "the pages declare more rows or bytes than one file holds"
                )
            }
        }
    }
}

impl std::error::Error for PageError {}

/// Reads the page headers of the row groups `row_groups` of `file`
/// (described by `metadata`) and checks that each page declares at most
/// [`MAX_PAGE_BYTES`] and the pages of each row group together at most
/// `budget` bytes decoded. The reader decodes one row group at a time, so
/// a file may declare more than `budget` in all when its row groups are
/// read one after another (the caller counts the rows it keeps), up to
/// [`MAX_FILE_DECODED_BYTES`] and [`MAX_FILE_ROWS`].
///
/// # Errors
///
/// [`PageError`] for a row group that does not exist, a column chunk
/// outside the file, a header that does not parse, a page larger than its
/// chunk, a dictionary encoded data page with no dictionary page before it
/// in its chunk, levels in another encoding than the store writes or past
/// their page, or declared sizes past the caps.
pub fn check_pages(
    file: &[u8],
    metadata: &ParquetMetaData,
    row_groups: &[usize],
    budget: usize,
) -> Result<DeclaredPages, PageError> {
    let mut declared = DeclaredPages::default();
    for &index in row_groups {
        let row_group = metadata
            .row_groups()
            .get(index)
            .ok_or(PageError::Malformed("row group"))?;
        let mut group = DeclaredPages::default();
        for column in row_group.columns() {
            let start = column
                .dictionary_page_offset()
                .unwrap_or_else(|| column.data_page_offset());
            let start = usize::try_from(start).map_err(|_| PageError::Malformed("offset"))?;
            let len = usize::try_from(column.compressed_size())
                .map_err(|_| PageError::Malformed("length"))?;
            let end = start
                .checked_add(len)
                .filter(|end| *end <= file.len())
                .ok_or(PageError::Malformed("range"))?;
            check_chunk(&file[start..end], budget, &mut group)?;
        }
        declared.rows = declared.rows.saturating_add(group.rows);
        declared.total_bytes = declared.total_bytes.saturating_add(group.total_bytes);
        declared.row_group_bytes = declared.row_group_bytes.max(group.total_bytes);
        declared.dictionary_bytes = declared.dictionary_bytes.max(group.dictionary_bytes);
        if declared.total_bytes > MAX_FILE_DECODED_BYTES || declared.rows > MAX_FILE_ROWS {
            return Err(PageError::FileTooLong);
        }
    }
    Ok(declared)
}

/// Walks the pages of one column chunk, adding what they declare to
/// `declared` (the totals of its row group so far).
///
/// # Errors
///
/// As [`check_pages`].
fn check_chunk(chunk: &[u8], budget: usize, declared: &mut DeclaredPages) -> Result<(), PageError> {
    let mut pos = 0;
    let mut has_dictionary = false;
    let mut rows = 0usize;
    while pos < chunk.len() {
        let mut cursor = Cursor {
            bytes: &chunk[pos..],
            pos: 0,
        };
        let header = cursor.page_header()?;
        let body = usize::try_from(header.compressed).map_err(|_| PageError::Malformed("size"))?;
        let decoded =
            usize::try_from(header.uncompressed).map_err(|_| PageError::Malformed("size"))?;
        if decoded > MAX_PAGE_BYTES {
            return Err(PageError::PageTooLarge(decoded));
        }
        header.check_levels()?;
        rows = rows.saturating_add(
            usize::try_from(header.values()).map_err(|_| PageError::Malformed("values"))?,
        );
        if header.needs_dictionary() && !has_dictionary {
            return Err(PageError::Malformed("dictionary"));
        }
        pos = pos
            .checked_add(cursor.pos)
            .and_then(|pos| pos.checked_add(body))
            .filter(|end| *end <= chunk.len())
            .ok_or(PageError::Malformed("size"))?;
        declared.total_bytes = declared.total_bytes.saturating_add(decoded);
        if declared.total_bytes > budget {
            return Err(PageError::TooLarge(declared.total_bytes));
        }
        if header.kind == DICTIONARY_PAGE {
            has_dictionary = true;
            declared.dictionary_bytes = declared.dictionary_bytes.saturating_add(decoded);
        }
    }
    declared.rows = declared.rows.max(rows);
    Ok(())
}

/// The `PageHeader` fields read here.
struct PageHeader {
    /// `type`.
    kind: i32,
    /// `uncompressed_page_size`.
    uncompressed: i32,
    /// `compressed_page_size`.
    compressed: i32,
    /// `data_page_header`, when present.
    data: Option<DataHeader>,
    /// `data_page_header_v2`, when present.
    data_v2: Option<DataHeaderV2>,
}

/// The `DataPageHeader` fields read here, each `None` when missing (the
/// Parquet reader refuses such a header with an error).
struct DataHeader {
    /// `num_values`, nulls included.
    values: Option<i32>,
    /// `encoding` of the values.
    encoding: Option<i32>,
    /// `definition_level_encoding`.
    definition_levels: Option<i32>,
    /// `repetition_level_encoding`.
    repetition_levels: Option<i32>,
}

/// The `DataPageHeaderV2` fields read here, each `None` when missing (the
/// Parquet reader refuses such a header with an error).
struct DataHeaderV2 {
    /// `num_values`, nulls included.
    values: Option<i32>,
    /// `encoding` of the values.
    encoding: Option<i32>,
    /// `definition_levels_byte_length`.
    definition_bytes: Option<i32>,
    /// `repetition_levels_byte_length`.
    repetition_bytes: Option<i32>,
}

impl PageHeader {
    /// Values this data page declares, nulls included; 0 for other pages.
    fn values(&self) -> i32 {
        let values = match self.kind {
            DATA_PAGE => self.data.as_ref().and_then(|data| data.values),
            DATA_PAGE_V2 => self.data_v2.as_ref().and_then(|data| data.values),
            _ => None,
        };
        values.unwrap_or(0)
    }

    /// Whether this is a data page whose values are dictionary indexes.
    fn needs_dictionary(&self) -> bool {
        let encoding = match self.kind {
            DATA_PAGE => self.data.as_ref().and_then(|data| data.encoding),
            DATA_PAGE_V2 => self.data_v2.as_ref().and_then(|data| data.encoding),
            _ => None,
        };
        matches!(encoding, Some(PLAIN_DICTIONARY | RLE_DICTIONARY))
    }

    /// Checks the levels the data page headers describe, whatever the
    /// page's type: the Parquet reader uses a version 2 header's sizes on
    /// any page that carries one.
    ///
    /// # Errors
    ///
    /// [`PageError::Malformed`] for version 1 levels that are not [`RLE`],
    /// or version 2 levels of a negative size or longer than the page,
    /// compressed or not (they are stored uncompressed in front of the
    /// values).
    fn check_levels(&self) -> Result<(), PageError> {
        const REFUSED: PageError = PageError::Malformed("levels");
        if let Some(data) = &self.data {
            let levels = [data.definition_levels, data.repetition_levels];
            if levels.into_iter().flatten().any(|level| level != RLE) {
                return Err(REFUSED);
            }
        }
        if let Some(data) = &self.data_v2 {
            let definition = data.definition_bytes.unwrap_or(0);
            let repetition = data.repetition_bytes.unwrap_or(0);
            if definition < 0 || repetition < 0 {
                return Err(REFUSED);
            }
            let page = self.compressed.min(self.uncompressed);
            if definition.checked_add(repetition).is_none_or(|n| n > page) {
                return Err(REFUSED);
            }
        }
        Ok(())
    }
}

/// A reader of Thrift compact-protocol bytes.
struct Cursor<'a> {
    /// The bytes.
    bytes: &'a [u8],
    /// The next byte to read.
    pos: usize,
}

impl Cursor<'_> {
    /// Bytes not read yet.
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    /// One byte.
    fn byte(&mut self) -> Result<u8, PageError> {
        let byte = *self
            .bytes
            .get(self.pos)
            .ok_or(PageError::Malformed("header"))?;
        self.pos += 1;
        Ok(byte)
    }

    /// Skips `n` bytes.
    fn skip_bytes(&mut self, n: usize) -> Result<(), PageError> {
        if n > self.remaining() {
            return Err(PageError::Malformed("header"));
        }
        self.pos += n;
        Ok(())
    }

    /// An unsigned LEB128 varint of at most ten bytes whose value fits a
    /// `u64` (the tenth byte may carry one bit).
    fn varint(&mut self) -> Result<u64, PageError> {
        let mut value = 0u64;
        for shift in (0..70).step_by(7) {
            let byte = self.byte()?;
            if shift == 63 && byte & 0x7e != 0 {
                return Err(PageError::Malformed("header"));
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(PageError::Malformed("header"))
    }

    /// A zigzag varint that must fit an `i32`.
    fn i32(&mut self) -> Result<i32, PageError> {
        let raw = self.varint()?;
        let value = i64::try_from(raw >> 1).map_err(|_| PageError::Malformed("header"))?
            ^ -i64::try_from(raw & 1).map_err(|_| PageError::Malformed("header"))?;
        i32::try_from(value).map_err(|_| PageError::Malformed("header"))
    }

    /// A count of list or map elements, each of which takes at least one
    /// byte, so a count past the bytes left is refused before any loop.
    fn count(&mut self, count: u64) -> Result<usize, PageError> {
        usize::try_from(count)
            .ok()
            .filter(|count| *count <= self.remaining())
            .ok_or(PageError::Malformed("header"))
    }

    /// Reads a struct whose fields 1 to `N` are all `i32`s or enums,
    /// returning those (`None` when missing) and skipping the rest. One of
    /// them with another wire type is refused, as the Parquet reader would
    /// read it as an `i32` all the same.
    fn i32_fields<const N: usize>(&mut self) -> Result<[Option<i32>; N], PageError> {
        let mut fields = [None; N];
        let mut last_id = 0i16;
        loop {
            let head = self.byte()?;
            if head == 0 {
                return Ok(fields);
            }
            let ty = head & 0x0f;
            last_id = self.field_id(head, last_id)?;
            let slot = usize::try_from(last_id)
                .ok()
                .and_then(|id| id.checked_sub(1))
                .and_then(|index| fields.get_mut(index));
            match (slot, ty) {
                (Some(slot), 5) => *slot = Some(self.i32()?),
                (Some(_), _) => return Err(PageError::Malformed("header")),
                (None, _) => self.skip_field(ty, 1)?,
            }
        }
    }

    /// Reads a `PageHeader` struct: its three leading fields and its data
    /// page headers, skipping the rest.
    fn page_header(&mut self) -> Result<PageHeader, PageError> {
        let (mut kind, mut uncompressed, mut compressed) = (None, None, None);
        let (mut data, mut data_v2) = (None, None);
        let mut last_id = 0i16;
        loop {
            let head = self.byte()?;
            if head == 0 {
                break;
            }
            let ty = head & 0x0f;
            let id = self.field_id(head, last_id)?;
            last_id = id;
            match (id, ty) {
                (1, 5) => kind = Some(self.i32()?),
                (2, 5) => uncompressed = Some(self.i32()?),
                (3, 5) => compressed = Some(self.i32()?),
                (5, 12) => {
                    let [values, encoding, definition_levels, repetition_levels] =
                        self.i32_fields()?;
                    data = Some(DataHeader {
                        values,
                        encoding,
                        definition_levels,
                        repetition_levels,
                    });
                }
                (8, 12) => {
                    let [values, _, _, encoding, definition_bytes, repetition_bytes] =
                        self.i32_fields()?;
                    data_v2 = Some(DataHeaderV2 {
                        values,
                        encoding,
                        definition_bytes,
                        repetition_bytes,
                    });
                }
                // The checksum, and the other page types' headers: a
                // dictionary page's starts with a count and an encoding.
                (4, 5) => {
                    self.i32()?;
                }
                (6, 12) => {
                    let [] = self.i32_fields()?;
                }
                (7, 12) => {
                    let [_, _] = self.i32_fields()?;
                }
                // The Parquet reader reads a field it knows as the type it
                // expects, whatever type the header gives, and would go on
                // from another byte than this scan does.
                (1..=8, _) => return Err(PageError::Malformed("header")),
                _ => self.skip_field(ty, 0)?,
            }
        }
        match (kind, uncompressed, compressed) {
            (Some(kind), Some(uncompressed), Some(compressed)) => Ok(PageHeader {
                kind,
                uncompressed,
                compressed,
                data,
                data_v2,
            }),
            _ => Err(PageError::Malformed("header")),
        }
    }

    /// A field's id: the delta in `head`'s high bits, or a zigzag `i16`
    /// that follows when they are zero.
    ///
    /// Ids are `i16` as in the Parquet reader, and an explicit id outside
    /// that range or a delta that overflows it is refused: the reader
    /// truncates such an id, so it would take a field this scan skipped
    /// (say id 65538) for one it checks (id 2, the uncompressed size).
    fn field_id(&mut self, head: u8, last_id: i16) -> Result<i16, PageError> {
        match head >> 4 {
            0 => i16::try_from(self.i32()?).map_err(|_| PageError::Malformed("header")),
            delta => last_id
                .checked_add(i16::from(delta))
                .ok_or(PageError::Malformed("header")),
        }
    }

    /// Skips a field's value of compact type `ty` (a boolean field carries
    /// its value in its type).
    fn skip_field(&mut self, ty: u8, depth: usize) -> Result<(), PageError> {
        match ty {
            1 | 2 => Ok(()),
            _ => self.skip_value(ty, depth),
        }
    }

    /// Skips one value of compact type `ty` as a list, set or map element
    /// (a boolean element takes one byte).
    fn skip_value(&mut self, ty: u8, depth: usize) -> Result<(), PageError> {
        if depth > MAX_DEPTH {
            return Err(PageError::Malformed("header"));
        }
        match ty {
            1..=3 => self.skip_bytes(1),
            4..=6 => self.varint().map(|_| ()),
            7 => self.skip_bytes(8),
            8 => {
                let len = self.varint()?;
                let len = usize::try_from(len).map_err(|_| PageError::Malformed("header"))?;
                self.skip_bytes(len)
            }
            9 | 10 => {
                let head = self.byte()?;
                let size = match head >> 4 {
                    15 => self.varint()?,
                    size => u64::from(size),
                };
                let size = self.count(size)?;
                let element = head & 0x0f;
                for _ in 0..size {
                    self.skip_value(element, depth + 1)?;
                }
                Ok(())
            }
            11 => {
                let size = self.varint()?;
                let size = self.count(size)?;
                if size == 0 {
                    return Ok(());
                }
                let types = self.byte()?;
                for _ in 0..size {
                    self.skip_value(types >> 4, depth + 1)?;
                    self.skip_value(types & 0x0f, depth + 1)?;
                }
                Ok(())
            }
            12 => {
                let mut last_id = 0i16;
                loop {
                    let head = self.byte()?;
                    if head == 0 {
                        return Ok(());
                    }
                    last_id = self.field_id(head, last_id)?;
                    self.skip_field(head & 0x0f, depth + 1)?;
                }
            }
            _ => Err(PageError::Malformed("header")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A compact-protocol `PageHeader` with `kind`, `uncompressed` and
    /// `compressed`, then `rest` before its stop byte.
    fn header(kind: i32, uncompressed: i32, compressed: i32, rest: &[u8]) -> Vec<u8> {
        let zigzag = |v: i32| {
            let mut out = Vec::new();
            let mut n = u64::from(u32::from_ne_bytes(((v << 1) ^ (v >> 31)).to_ne_bytes()));
            loop {
                let byte = u8::try_from(n & 0x7f).expect("seven bits");
                n >>= 7;
                if n == 0 {
                    out.push(byte);
                    return out;
                }
                out.push(byte | 0x80);
            }
        };
        let mut out = vec![0x15];
        out.extend(zigzag(kind));
        out.push(0x15);
        out.extend(zigzag(uncompressed));
        out.push(0x15);
        out.extend(zigzag(compressed));
        out.extend_from_slice(rest);
        out.push(0);
        out
    }

    /// Walks `chunk` with `budget`.
    fn walk(chunk: &[u8], budget: usize) -> Result<DeclaredPages, PageError> {
        let mut declared = DeclaredPages::default();
        check_chunk(chunk, budget, &mut declared).map(|()| declared)
    }

    #[test]
    fn pages_add_up_and_dictionaries_are_noted() {
        // A dictionary page with a nested struct (field 7: i32 field 1 = 3).
        let mut chunk = header(2, 40, 2, &[0x4c, 0x15, 0x06, 0x00]);
        chunk.extend_from_slice(&[0xaa, 0xbb]);
        // A data page with a binary (field 9) and a list of three bytes.
        chunk.extend(header(
            0,
            100,
            1,
            &[0x68, 0x02, b'h', b'i', 0x19, 0x33, 1, 2, 3],
        ));
        chunk.push(0xcc);
        let declared = walk(&chunk, 1_000).expect("pages");
        assert_eq!(declared.total_bytes, 140);
        assert_eq!(declared.dictionary_bytes, 40);
        assert_eq!(walk(&chunk, 100), Err(PageError::TooLarge(140)));
    }

    #[test]
    fn huge_or_broken_pages_are_refused() {
        let page = header(0, i32::MAX, 1, &[]);
        assert!(matches!(
            walk(&[page, vec![0]].concat(), usize::MAX),
            Err(PageError::PageTooLarge(_))
        ));
        assert!(walk(&header(0, -1, 0, &[]), usize::MAX).is_err());
        assert!(
            walk(&header(0, 10, 99, &[]), usize::MAX).is_err(),
            "past the chunk"
        );
        assert!(walk(&[0x15, 0x00], usize::MAX).is_err(), "no sizes");
        assert!(walk(&[0x15], usize::MAX).is_err(), "cut short");
        // A list that claims more elements than bytes left.
        assert!(walk(
            &header(0, 1, 0, &[0x19, 0xf5, 0xff, 0xff, 0x03]),
            usize::MAX
        )
        .is_err());
        // An explicit field id past `i16` (65538, which the Parquet reader
        // truncates to 2, the uncompressed size) or a delta past it.
        let mut wide = vec![0x05];
        wide.extend_from_slice(&[0x84, 0x80, 0x08]);
        wide.extend_from_slice(&[0xfe, 0xff, 0xff, 0xff, 0x0f]);
        assert!(walk(&header(0, 1, 0, &wide), usize::MAX).is_err());
        let mut near = vec![0x05, 0xfc, 0xff, 0x03, 0x00];
        near.push(0xf5);
        near.push(0x00);
        assert!(walk(&header(0, 1, 0, &near), usize::MAX).is_err());
        // A varint whose tenth byte carries more than the one bit a u64
        // has left; the same with one bit is a valid (if huge) field id.
        let mut wide_varint = vec![0x05];
        wide_varint.extend_from_slice(&[0xff; 9]);
        wide_varint.push(0x02);
        assert!(walk(&header(0, 1, 0, &wide_varint), usize::MAX).is_err());
        let mut reader = Cursor {
            bytes: &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01],
            pos: 0,
        };
        assert_eq!(reader.varint(), Ok(u64::MAX));
        // Structs nested past the depth limit.
        let deep = [vec![0x1c; 40], vec![0; 41]].concat();
        assert!(walk(&header(0, 1, 0, &deep), usize::MAX).is_err());
    }

    /// A `DataPageHeader` field (5) with these encodings of the values, the
    /// definition levels and the repetition levels.
    fn data_header(encoding: u8, definition: u8, repetition: u8) -> Vec<u8> {
        vec![
            0x2c,
            0x15,
            0x02,
            0x15,
            encoding * 2,
            0x15,
            definition * 2,
            0x15,
            repetition * 2,
            0x00,
        ]
    }

    /// A `DataPageHeaderV2` field (8) with this encoding of the values and
    /// these zigzag varints as the definition and repetition level sizes.
    fn data_header_v2(encoding: u8, definition: &[u8], repetition: &[u8]) -> Vec<u8> {
        let mut out = vec![0x5c, 0x15, 0x02, 0x15, 0x00, 0x15, 0x02, 0x15, encoding * 2];
        out.push(0x15);
        out.extend_from_slice(definition);
        out.push(0x15);
        out.extend_from_slice(repetition);
        out.push(0x00);
        out
    }

    #[test]
    fn a_dictionary_encoded_page_follows_its_dictionary() {
        let refused = Err(PageError::Malformed("dictionary"));
        let dictionary = header(DICTIONARY_PAGE, 8, 0, &[]);
        for encoding in [2, 8] {
            for data in [
                header(DATA_PAGE, 4, 0, &data_header(encoding, 3, 3)),
                header(DATA_PAGE_V2, 4, 0, &data_header_v2(encoding, &[0], &[0])),
            ] {
                assert_eq!(walk(&data, 100), refused);
                let late = [data.clone(), dictionary.clone()].concat();
                assert_eq!(walk(&late, 100), refused);
                let good = [dictionary.clone(), data.clone(), data].concat();
                assert_eq!(walk(&good, 100).expect("pages").total_bytes, 16);
            }
        }
        // Other encodings need none.
        assert!(walk(&header(DATA_PAGE, 4, 0, &data_header(0, 3, 3)), 100).is_ok());
        let plain = header(DATA_PAGE_V2, 4, 0, &data_header_v2(0, &[0], &[0]));
        assert!(walk(&plain, 100).is_ok());
        // Each chunk needs its own dictionary, as the reader starts over.
        let mut declared = DeclaredPages::default();
        check_chunk(&dictionary, 100, &mut declared).expect("a dictionary alone");
        let data = header(DATA_PAGE, 4, 0, &data_header(8, 3, 3));
        assert_eq!(
            check_chunk(&data, 100, &mut declared).map(|()| declared),
            refused
        );
    }

    #[test]
    fn levels_are_run_length_encoded_and_inside_their_page() {
        let refused = Err(PageError::Malformed("levels"));
        for (definition, repetition) in [(4, 3), (3, 4), (0, 3)] {
            let page = header(DATA_PAGE, 4, 0, &data_header(0, definition, repetition));
            assert_eq!(walk(&page, 100), refused);
        }
        // Two bytes of definition and one of repetition levels.
        let levels = data_header_v2(0, &[4], &[2]);
        let page = |kind, decoded, stored: i32| {
            let body = vec![0; usize::try_from(stored).expect("size")];
            walk(
                &[header(kind, decoded, stored, &levels), body].concat(),
                100,
            )
        };
        assert!(page(DATA_PAGE_V2, 3, 3).is_ok());
        assert_eq!(page(DATA_PAGE_V2, 3, 2), refused);
        assert_eq!(page(DATA_PAGE_V2, 2, 3), refused);
        assert_eq!(page(DICTIONARY_PAGE, 2, 3), refused, "on any page type");
        // Negative sizes, and two whose sum passes an `i32`.
        let huge = [0xfe, 0xff, 0xff, 0xff, 0x0f];
        for (definition, repetition) in [
            (&[1][..], &[4][..]),
            (&[4][..], &[1][..]),
            (&huge[..], &huge[..]),
        ] {
            let levels = data_header_v2(0, definition, repetition);
            assert_eq!(walk(&header(DATA_PAGE_V2, 4, 0, &levels), 100), refused);
        }
    }

    #[test]
    fn data_page_headers_of_the_wrong_type_are_refused() {
        let refused = Err(PageError::Malformed("header"));
        // Fields 5 to 8 as an `i32` rather than a struct, and field 4 (the
        // checksum) as text rather than an `i32`.
        for rest in [
            [0x25, 0x02],
            [0x35, 0x02],
            [0x45, 0x02],
            [0x55, 0x02],
            [0x18, 0x00],
        ] {
            assert_eq!(walk(&header(DATA_PAGE, 4, 0, &rest), 100), refused);
        }
        // An encoding (field 2) sent as an `i64`.
        let rest = [0x2c, 0x15, 0x02, 0x16, 0x10, 0x00];
        assert_eq!(walk(&header(DATA_PAGE, 4, 0, &rest), 100), refused);
        // The checksum and an index page header as they should be.
        let rest = [0x15, 0x02, 0x2c, 0x00];
        assert!(walk(&header(1, 4, 0, &rest), 100).is_ok());
        // Fields past the ones read are skipped: statistics (field 5).
        let mut rest = data_header(0, 3, 3);
        rest.pop();
        rest.extend_from_slice(&[0x1c, 0x36, 0x00, 0x00, 0x00]);
        assert!(walk(&header(DATA_PAGE, 4, 0, &rest), 100).is_ok());
    }

    #[test]
    fn rows_are_counted_and_a_negative_count_is_refused() {
        // Each page declares one value (`0x02`); a chunk counts the sum and
        // a row group its longest column.
        let one = header(DATA_PAGE, 4, 0, &data_header(0, 3, 3));
        let two = header(DATA_PAGE_V2, 4, 0, &data_header_v2(0, &[0], &[0]));
        let mut declared = DeclaredPages::default();
        check_chunk(&[one.clone(), two].concat(), 100, &mut declared).expect("two pages");
        check_chunk(&one, 100, &mut declared).expect("one page");
        assert_eq!(declared.rows, 2);
        let mut negative = data_header(0, 3, 3);
        negative[2] = 0x01;
        assert_eq!(
            walk(&header(DATA_PAGE, 4, 0, &negative), 100),
            Err(PageError::Malformed("values"))
        );
    }
}
