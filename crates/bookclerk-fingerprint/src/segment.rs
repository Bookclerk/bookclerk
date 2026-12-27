//! One stored piece of a print: up to [`MAX_HASHES`] hashes in
//! Chromaprint's compressed encoding, the one `fpcalc` prints (before its
//! base64) and AcoustID accepts.
//!
//! The bytes are:
//!
//! | Part | Bytes |
//! | --- | --- |
//! | Algorithm | 1: [`crate::ALGORITHM_ID`] |
//! | Count | 3: the number of hashes, big-endian |
//! | Normal values | 3 bits each, packed from the low bit of each byte |
//! | Exceptional values | 5 bits each, packed the same way |
//!
//! Each hash is combined by exclusive-or with the one before it (the first
//! with zero), and the set bits of the result are written as the distances
//! from one set bit to the next, counted from 1, then a 0 that ends the
//! hash. A distance of 7 or more is written as 7 in the normal values and
//! the rest (0 to 31) in the exceptional ones. Neighbouring hashes of
//! speech differ in a few bits, so a hash takes about two bytes.
//!
//! Segments reach other libraries and the catalog, so [`decode`] treats
//! its input as untrusted: it accepts exactly the bytes [`encode`] writes
//! for some hashes and nothing else (no spare bytes, no set padding bits,
//! no distance past bit 32), which makes the encoding of a run of hashes
//! unique.

use rusty_chromaprint::{Configuration, FingerprintCompressor};

use crate::ALGORITHM_ID;

/// Most hashes one segment holds: a little over four minutes. At the
/// encoding's worst (every bit flipping at every hash) such a segment is
/// under 25 KiB, so it fits the 64 KiB a database cell is always allowed
/// even in a text encoding a third larger.
pub const MAX_HASHES: usize = 2048;

/// Most bytes [`encode`] writes: the header, 33 normal values for every
/// hash and no exceptional ones.
pub const MAX_BYTES: usize = HEADER_BYTES + (MAX_HASHES * 33 * 3).div_ceil(8);

/// Bytes before the packed values: the algorithm and the count.
const HEADER_BYTES: usize = 4;

/// The normal value that says "the distance continues in the exceptional
/// values".
const ESCAPE: u8 = 7;

/// Why bytes are not a segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SegmentError {
    /// The bytes end before the header, or before every hash is ended.
    #[error("segment is truncated")]
    Truncated,
    /// The first byte names another algorithm.
    #[error("segment is of another fingerprint algorithm ({0})")]
    Algorithm(u8),
    /// The count is zero or over [`MAX_HASHES`], or a print's segments
    /// hold more hashes together than a print may.
    #[error("segment holds too many hashes or none")]
    TooManyHashes,
    /// A distance points past the 32nd bit of a hash.
    #[error("segment sets a bit past the end of a hash")]
    BitOutOfRange,
    /// Bytes follow the last value, or the unused bits of a last byte are
    /// set.
    #[error("segment has trailing data")]
    Trailing,
}

/// Encodes `hashes` as one segment.
///
/// # Arguments
///
/// * `hashes` - 1 to [`MAX_HASHES`] hashes; a longer run is cut to
///   [`MAX_HASHES`], since a caller splits a print with
///   [`crate::Print::segments`].
///
/// # Returns
///
/// The segment's bytes, at most [`MAX_BYTES`].
#[must_use]
pub fn encode(hashes: &[u32]) -> Vec<u8> {
    let hashes = hashes
        .get(..hashes.len().min(MAX_HASHES))
        .unwrap_or_default();
    let config: Configuration = crate::configuration();
    FingerprintCompressor::from(&config).compress(hashes)
}

/// Reads values of `width` bits packed from the low bit of each byte.
struct Unpacker<'a> {
    /// The packed bytes.
    bytes: &'a [u8],
    /// Bits of each value: 3 or 5.
    width: usize,
    /// Values read so far.
    taken: usize,
}

impl<'a> Unpacker<'a> {
    /// A reader of `width`-bit values over `bytes`.
    const fn new(bytes: &'a [u8], width: usize) -> Self {
        Self {
            bytes,
            width,
            taken: 0,
        }
    }

    /// The next value, or `None` when the bytes hold no whole value more.
    fn next(&mut self) -> Option<u8> {
        let first_bit = self.taken * self.width;
        let last_bit = first_bit + self.width - 1;
        let low = u16::from(*self.bytes.get(first_bit / 8)?);
        // A value may straddle two bytes; the second must be there then.
        let high = if last_bit / 8 == first_bit / 8 {
            0
        } else {
            u16::from(*self.bytes.get(last_bit / 8)?)
        };
        let joined = low | (high << 8);
        let mask = (1u16 << self.width) - 1;
        self.taken += 1;
        u8::try_from((joined >> (first_bit % 8)) & mask).ok()
    }

    /// Bytes the values read so far occupy.
    const fn bytes_used(&self) -> usize {
        (self.taken * self.width).div_ceil(8)
    }

    /// Whether every bit after the values read so far, up to the end of
    /// their last byte, is zero.
    fn padding_is_zero(&self) -> bool {
        let used_bits = self.taken * self.width;
        let spare = used_bits % 8;
        if spare == 0 {
            return true;
        }
        self.bytes
            .get(used_bits / 8)
            .is_some_and(|last| last >> spare == 0)
    }
}

/// Decodes one segment.
///
/// # Arguments
///
/// * `bytes` - Untrusted bytes.
///
/// # Returns
///
/// The segment's hashes: 1 to [`MAX_HASHES`].
///
/// # Errors
///
/// A [`SegmentError`] for anything [`encode`] would not have written.
pub fn decode(bytes: &[u8]) -> Result<Vec<u32>, SegmentError> {
    let (header, body) = bytes
        .split_at_checked(HEADER_BYTES)
        .ok_or(SegmentError::Truncated)?;
    let &[algorithm, c2, c1, c0] = header else {
        return Err(SegmentError::Truncated);
    };
    if algorithm != ALGORITHM_ID {
        return Err(SegmentError::Algorithm(algorithm));
    }
    let count = usize::from(c2) << 16 | usize::from(c1) << 8 | usize::from(c0);
    if count == 0 || count > MAX_HASHES {
        return Err(SegmentError::TooManyHashes);
    }

    // First pass: the normal values run until `count` hashes are ended;
    // only then is it known where the exceptional values start.
    let mut normal = Unpacker::new(body, 3);
    let mut ended = 0;
    let mut escapes = 0usize;
    while ended < count {
        match normal.next().ok_or(SegmentError::Truncated)? {
            0 => ended += 1,
            ESCAPE => escapes += 1,
            _ => {}
        }
    }
    if !normal.padding_is_zero() {
        return Err(SegmentError::Trailing);
    }
    let exceptional_bytes = body
        .get(normal.bytes_used()..)
        .ok_or(SegmentError::Truncated)?;
    if exceptional_bytes.len() != (escapes * 5).div_ceil(8) {
        return Err(if exceptional_bytes.len() < (escapes * 5).div_ceil(8) {
            SegmentError::Truncated
        } else {
            SegmentError::Trailing
        });
    }

    // Second pass: rebuild each hash from its distances.
    let mut normal = Unpacker::new(body, 3);
    let mut exceptional = Unpacker::new(exceptional_bytes, 5);
    let mut hashes = Vec::with_capacity(count);
    let mut previous = 0u32;
    for _ in 0..count {
        let mut delta = 0u32;
        let mut bit = 0u32;
        loop {
            let value = normal.next().ok_or(SegmentError::Truncated)?;
            if value == 0 {
                break;
            }
            let step = if value == ESCAPE {
                u32::from(ESCAPE) + u32::from(exceptional.next().ok_or(SegmentError::Truncated)?)
            } else {
                u32::from(value)
            };
            bit += step;
            if bit > 32 {
                return Err(SegmentError::BitOutOfRange);
            }
            delta |= 1 << (bit - 1);
        }
        previous ^= delta;
        hashes.push(previous);
    }
    if !exceptional.padding_is_zero() {
        return Err(SegmentError::Trailing);
    }
    Ok(hashes)
}

#[cfg(test)]
// Test code: a failed assertion is the test failing.
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn hashes_survive_a_round_trip() {
        for hashes in [
            vec![0u32],
            vec![u32::MAX],
            vec![1, 1, 1],
            vec![0x8000_0000, 0x0000_0001, 0x8000_0001, 0],
            vec![0x0100_0000, 0x4000_0080, 0xdead_beef, 0x1234_5678],
            (0..MAX_HASHES)
                .map(|i| u32::try_from(i).unwrap().wrapping_mul(2_654_435_761))
                .collect(),
        ] {
            let bytes = encode(&hashes);
            assert!(bytes.len() <= MAX_BYTES);
            assert_eq!(decode(&bytes).unwrap(), hashes, "{hashes:x?}");
        }
    }

    #[test]
    fn the_worst_case_fits_the_cap() {
        // Alternating all-ones and zero: every bit flips at every hash.
        let hashes: Vec<u32> = (0..MAX_HASHES)
            .map(|i| if i % 2 == 0 { u32::MAX } else { 0 })
            .collect();
        let bytes = encode(&hashes);
        assert_eq!(bytes.len(), MAX_BYTES);
        assert_eq!(decode(&bytes).unwrap(), hashes);
        const { assert!(MAX_BYTES < 64 * 1024) };
    }

    #[test]
    fn a_long_run_is_cut_to_one_segment() {
        let bytes = encode(&vec![5; MAX_HASHES + 9]);
        assert_eq!(decode(&bytes).unwrap().len(), MAX_HASHES);
    }

    #[test]
    fn the_layout_is_chromaprints() {
        // One hash with bits 1 and 9 set: distances 1 and 8 (7 + 1), end.
        let bytes = encode(&[0x0000_0101]);
        assert_eq!(bytes, [ALGORITHM_ID, 0, 0, 1, 0b0011_1001, 0, 1]);
        assert_eq!(decode(&bytes).unwrap(), [0x0000_0101]);
    }

    #[test]
    fn malformed_segments_are_refused() {
        let good = encode(&[0x0000_0101, 0x0000_0100]);
        assert_eq!(decode(&[]), Err(SegmentError::Truncated));
        assert_eq!(decode(&good[..3]), Err(SegmentError::Truncated));
        assert_eq!(decode(&good[..5]), Err(SegmentError::Truncated));
        assert_eq!(
            decode(&good[..good.len() - 1]),
            Err(SegmentError::Truncated)
        );

        let mut other = good.clone();
        other[0] = 2;
        assert_eq!(decode(&other), Err(SegmentError::Algorithm(2)));

        assert_eq!(
            decode(&[ALGORITHM_ID, 0, 0, 0]),
            Err(SegmentError::TooManyHashes)
        );
        assert_eq!(
            decode(&[ALGORITHM_ID, 0, 0x10, 1, 0]),
            Err(SegmentError::TooManyHashes)
        );

        let mut longer = good.clone();
        longer.push(0);
        assert_eq!(decode(&longer), Err(SegmentError::Trailing));

        // One empty hash, with a padding bit set after its end marker.
        assert_eq!(
            decode(&[ALGORITHM_ID, 0, 0, 1, 0b0000_1000]),
            Err(SegmentError::Trailing)
        );
        // One hash whose only distance is 7 + 0, with exceptional padding set.
        assert_eq!(
            decode(&[ALGORITHM_ID, 0, 0, 1, 0b0000_0111, 0b0010_0000]),
            Err(SegmentError::Trailing)
        );
        assert_eq!(
            decode(&[ALGORITHM_ID, 0, 0, 1, 0b0000_0111, 0]).unwrap(),
            [0x40]
        );
        // An escape whose exceptional value is missing.
        assert_eq!(
            decode(&[ALGORITHM_ID, 0, 0, 1, 0b0000_0111]),
            Err(SegmentError::Truncated)
        );
        // 7 + 31 = bit 38.
        assert_eq!(
            decode(&[ALGORITHM_ID, 0, 0, 1, 0b0000_0111, 0b0001_1111]),
            Err(SegmentError::BitOutOfRange)
        );
    }
}
