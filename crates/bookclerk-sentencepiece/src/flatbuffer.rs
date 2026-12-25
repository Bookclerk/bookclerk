//! Finding fields and vectors in a FlatBuffer.
//!
//! Covers what the SentencePiece Lite schema uses: tables, scalars and
//! vectors. Every read is checked against the end of the buffer, and an
//! offset that leaves it reads as "absent".

use std::ops::Range;

/// Most bytes a FlatBuffer has; its offsets are signed 32-bit numbers.
pub(crate) const MAX_BUFFER_BYTES: usize = 0x7FFF_FFFF;

/// The little-endian `u32` at `at`, or `None` past the end.
#[inline]
pub(crate) fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let field = bytes.get(at..)?.first_chunk()?;
    Some(u32::from_le_bytes(*field))
}

/// The little-endian `u16` at `at` as a length, or `None` past the end.
fn u16_at(bytes: &[u8], at: usize) -> Option<usize> {
    let field = bytes.get(at..)?.first_chunk()?;
    Some(usize::from(u16::from_le_bytes(*field)))
}

/// Follows the offset stored at `at`, which counts from `at` itself.
pub(crate) fn follow(bytes: &[u8], at: usize) -> Option<usize> {
    let offset = usize::try_from(u32_at(bytes, at)?).ok()?;
    at.checked_add(offset)
}

/// Where the elements of the vector at `at` are: a count, then that many
/// elements of `element_bytes` each.
///
/// # Returns
///
/// The bytes of the elements, inside the buffer, or `None` when the vector
/// does not fit in it.
pub(crate) fn vector(bytes: &[u8], at: usize, element_bytes: usize) -> Option<Range<usize>> {
    let count = usize::try_from(u32_at(bytes, at)?).ok()?;
    let start = at.checked_add(4)?;
    let end = start.checked_add(count.checked_mul(element_bytes)?)?;
    (end <= bytes.len()).then_some(start..end)
}

/// One table of a buffer. Fields are named by their place in the schema,
/// counting from zero.
#[derive(Clone, Copy)]
pub(crate) struct Table<'b> {
    /// The whole buffer.
    bytes: &'b [u8],
    /// Where the table starts.
    at: usize,
    /// Where the table's field list starts.
    fields: usize,
    /// Bytes of the field list.
    fields_bytes: usize,
}

impl<'b> Table<'b> {
    /// The buffer's root table.
    pub(crate) fn root(bytes: &'b [u8]) -> Option<Self> {
        Self::at(bytes, follow(bytes, 0)?)
    }

    /// The table at `at`.
    fn at(bytes: &'b [u8], at: usize) -> Option<Self> {
        // The table starts with the signed distance back to its field list.
        let distance = i64::from(u32_at(bytes, at)?.cast_signed());
        let fields = usize::try_from(i64::try_from(at).ok()?.checked_sub(distance)?).ok()?;
        Some(Self {
            bytes,
            at,
            fields,
            fields_bytes: u16_at(bytes, fields)?,
        })
    }

    /// Where field `index` is stored, or `None` when the table leaves it
    /// out.
    fn field(&self, index: usize) -> Option<usize> {
        // Two 16-bit sizes come before the list's entries.
        let entry = 4 + 2 * index;
        if entry + 2 > self.fields_bytes {
            return None;
        }
        match u16_at(self.bytes, self.fields.checked_add(entry)?)? {
            0 => None,
            offset => self.at.checked_add(offset),
        }
    }

    /// Field `index` as a byte, or `default` when it is left out.
    pub(crate) fn byte(&self, index: usize, default: u8) -> u8 {
        self.field(index)
            .and_then(|at| self.bytes.get(at).copied())
            .unwrap_or(default)
    }

    /// Field `index` as a flag, or `default` when it is left out.
    pub(crate) fn flag(&self, index: usize, default: bool) -> bool {
        self.byte(index, u8::from(default)) != 0
    }

    /// Field `index` as a signed number, or `default` when it is left out.
    pub(crate) fn int(&self, index: usize, default: i32) -> i32 {
        self.field(index)
            .and_then(|at| u32_at(self.bytes, at))
            .map_or(default, u32::cast_signed)
    }

    /// The table field `index` points to.
    pub(crate) fn table(&self, index: usize) -> Option<Self> {
        Self::at(self.bytes, follow(self.bytes, self.field(index)?)?)
    }

    /// Whether the table has field `index`.
    pub(crate) fn has(&self, index: usize) -> bool {
        self.field(index).is_some()
    }

    /// Where the elements of vector field `index` are; see [`vector`].
    pub(crate) fn vector(&self, index: usize, element_bytes: usize) -> Option<Range<usize>> {
        vector(
            self.bytes,
            follow(self.bytes, self.field(index)?)?,
            element_bytes,
        )
    }
}
