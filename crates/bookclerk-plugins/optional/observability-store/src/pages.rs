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
//! Page headers are Thrift structs in the compact protocol; only the three
//! leading `PageHeader` fields matter here (`type`, `uncompressed_page_size`
//! and `compressed_page_size`), and every other field is skipped by its
//! wire type.

use parquet::file::metadata::ParquetMetaData;

/// Largest one page may declare decoded, in bytes. The store's own writer
/// keeps pages near 1 MiB; a single long value can make one larger.
pub const MAX_PAGE_BYTES: usize = 16 * 1024 * 1024;

/// Deepest nesting of Thrift structs, lists and maps read.
const MAX_DEPTH: usize = 16;

/// `PageHeader.type` of a dictionary page.
const DICTIONARY_PAGE: i32 = 2;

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
        }
    }
}

impl std::error::Error for PageError {}

/// Reads the page headers of the row groups `row_groups` of `file`
/// (described by `metadata`) and checks that each page declares at most
/// [`MAX_PAGE_BYTES`] and the pages of each row group together at most
/// `budget` bytes decoded. The reader decodes one row group at a time, so
/// a file may declare more than `budget` in all when its row groups are
/// read one after another (the caller counts the rows it keeps).
///
/// # Errors
///
/// [`PageError`] for a row group that does not exist, a column chunk
/// outside the file, a header that does not parse, a page larger than its
/// chunk, or declared sizes past the caps.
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
        declared.total_bytes = declared.total_bytes.saturating_add(group.total_bytes);
        declared.row_group_bytes = declared.row_group_bytes.max(group.total_bytes);
        declared.dictionary_bytes = declared.dictionary_bytes.max(group.dictionary_bytes);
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
            declared.dictionary_bytes = declared.dictionary_bytes.saturating_add(decoded);
        }
    }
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

    /// Reads a `PageHeader` struct: its three leading fields, skipping the
    /// rest.
    fn page_header(&mut self) -> Result<PageHeader, PageError> {
        let (mut kind, mut uncompressed, mut compressed) = (None, None, None);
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
                (1..=3, _) => return Err(PageError::Malformed("header")),
                _ => self.skip_field(ty, 0)?,
            }
        }
        match (kind, uncompressed, compressed) {
            (Some(kind), Some(uncompressed), Some(compressed)) => Ok(PageHeader {
                kind,
                uncompressed,
                compressed,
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
        let mut chunk = header(2, 40, 2, &[0x1c, 0x15, 0x06, 0x00]);
        chunk.extend_from_slice(&[0xaa, 0xbb]);
        // A data page with a binary (field 4) and a list of three bytes.
        chunk.extend(header(
            0,
            100,
            1,
            &[0x18, 0x02, b'h', b'i', 0x19, 0x33, 1, 2, 3],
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
}
