//! Looking strings up in a double-array trie.
//!
//! The trie is an array of 32-bit units. A unit is a node, and the child
//! for a byte is at `node ^ offset ^ byte`, where it must carry that byte
//! as its label:
//!
//! | Bits | Of a node | Of a leaf |
//! | --- | --- | --- |
//! | 0 to 7 | label | value |
//! | 8 | whether a string ends here | value |
//! | 9 | whether the offset is stored divided by 256 | value |
//! | 10 to 30 | offset | value |
//! | 31 | 0 | 1 |
//!
//! The value of a string that ends at a node is in the leaf at
//! `node ^ offset`.

/// Marks a leaf, and so also "no node here" for a unit past the end.
const LEAF: u32 = 1 << 31;

/// Set when a string ends at the node.
const HAS_VALUE: u32 = 1 << 8;

/// Set when the offset is stored divided by 256.
const WIDE_OFFSET: u32 = 1 << 9;

/// The root node.
pub(crate) const ROOT: u32 = 0;

/// A trie over the bytes of the model file.
#[derive(Clone, Copy)]
pub(crate) struct Trie<'b> {
    /// The units, little-endian.
    units: &'b [[u8; 4]],
}

/// How far a unit's children are from it.
#[inline]
fn offset(unit: u32) -> u32 {
    if unit & WIDE_OFFSET == 0 {
        unit >> 10
    } else {
        (unit >> 2) & !0xFF
    }
}

impl<'b> Trie<'b> {
    /// A trie over `bytes`; bytes after the last whole unit are ignored.
    pub(crate) fn new(bytes: &'b [u8]) -> Self {
        Self {
            units: bytes.as_chunks().0,
        }
    }

    /// The unit at `node`. Past the end it is a leaf, which no byte leads
    /// to, so a walk stops there.
    #[inline]
    fn unit(self, node: u32) -> u32 {
        usize::try_from(node)
            .ok()
            .and_then(|node| self.units.get(node))
            .map_or(LEAF, |unit| u32::from_le_bytes(*unit))
    }

    /// The child of `node` (whose unit is `unit`) for `byte`, with its unit.
    #[inline]
    fn child(self, node: u32, unit: u32, byte: u8) -> Option<(u32, u32)> {
        let child = node ^ offset(unit) ^ u32::from(byte);
        let unit = self.unit(child);
        (unit & (LEAF | 0xFF) == u32::from(byte)).then_some((child, unit))
    }

    /// The node `key` leads to from `node`, or `None` when the trie has no
    /// such string.
    #[inline]
    pub(crate) fn walk(self, node: u32, key: &[u8]) -> Option<u32> {
        let mut at = (node, self.unit(node));
        for byte in key {
            at = self.child(at.0, at.1, *byte)?;
        }
        Some(at.0)
    }

    /// The value of the string that ends at `node`, whose unit is `unit`.
    #[inline]
    fn value_of(self, node: u32, unit: u32) -> Option<u32> {
        (unit & HAS_VALUE != 0).then(|| self.unit(node ^ offset(unit)) & !LEAF)
    }

    /// The value of the string that ends at `node`, or `None` when none
    /// does.
    #[inline]
    pub(crate) fn value(self, node: u32) -> Option<u32> {
        self.value_of(node, self.unit(node))
    }

    /// The value of exactly `key`.
    pub(crate) fn get(self, key: &[u8]) -> Option<u32> {
        self.value(self.walk(ROOT, key)?)
    }

    /// The longest string of the trie that `text` starts with: its value
    /// and its length in bytes.
    pub(crate) fn longest_prefix(self, text: &[u8]) -> Option<(u32, usize)> {
        let mut at = (ROOT, self.unit(ROOT));
        let mut longest = None;
        for (index, byte) in text.iter().enumerate() {
            let Some(child) = self.child(at.0, at.1, *byte) else {
                break;
            };
            at = child;
            if let Some(value) = self.value_of(at.0, at.1) {
                longest = Some((value, index + 1));
            }
        }
        longest
    }
}
