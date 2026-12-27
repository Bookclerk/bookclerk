//! A stretch of a print's bytes, cut from the few stored segments that hold
//! it.
//!
//! A print's bytes are what its digest hashes ([`crate::Print::digest`]):
//! [`ALGORITHM_ID`], then every hash, big-endian. A long book's print is
//! about a megabyte, so a reader takes it a stretch at a time, and only the
//! segments under each stretch are read and decoded.

use crate::segment::{self, SegmentError, MAX_HASHES};
use crate::{ALGORITHM_ID, MAX_PRINT_HASHES};

/// Bytes of one hash.
const HASH_BYTES: u64 = 4;

/// Bytes before the first hash: the algorithm's number.
const HEAD_BYTES: u64 = 1;

/// Hashes in every stored segment but a print's last.
const SEGMENT_HASHES: u64 = 2048;

const _: () = assert!(MAX_HASHES == 2048);

/// How many bytes a print of `hashes` hashes has; `None` for more hashes
/// than a print holds.
#[must_use]
pub fn size(hashes: u64) -> Option<u32> {
    if usize::try_from(hashes).ok()? > MAX_PRINT_HASHES {
        return None;
    }
    u32::try_from(HEAD_BYTES + HASH_BYTES * hashes).ok()
}

/// A stretch of a print's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// The first byte of the stretch.
    start: u64,
    /// The byte after its last, were the print long enough.
    end: u64,
}

impl Window {
    /// The `most` bytes from `offset` on.
    #[must_use]
    pub fn new(offset: u32, most: u32) -> Self {
        Self {
            start: u64::from(offset),
            end: u64::from(offset) + u64::from(most),
        }
    }

    /// The segments that hold the stretch, were the print long enough: the
    /// first one's position from 0, and how many.
    #[must_use]
    pub fn segments(&self) -> (u32, u32) {
        let first = self.start.saturating_sub(HEAD_BYTES) / HASH_BYTES / SEGMENT_HASHES;
        let end = self
            .end
            .saturating_sub(HEAD_BYTES)
            .div_ceil(HASH_BYTES)
            .div_ceil(SEGMENT_HASHES);
        let clamp = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
        (clamp(first), clamp(end.saturating_sub(first)))
    }

    /// Cuts the stretch out of a print.
    ///
    /// # Arguments
    ///
    /// * `hashes` - Number of hashes in the whole print.
    /// * `segments` - The print's segments that [`Self::segments`] names, in
    ///   order; fewer where the print ends.
    ///
    /// # Returns
    ///
    /// The bytes, fewer than asked at the print's end and none past it.
    ///
    /// # Errors
    ///
    /// The [`SegmentError`] of a segment that does not decode, or
    /// [`SegmentError::Truncated`] when the segments do not hold the hashes
    /// the print should have there.
    pub fn cut(&self, hashes: u64, segments: &[Vec<u8>]) -> Result<Vec<u8>, SegmentError> {
        let size = size(hashes).ok_or(SegmentError::TooManyHashes)?;
        let end = self.end.min(u64::from(size));
        if self.start >= end {
            return Ok(Vec::new());
        }
        let first = u64::from(self.segments().0) * SEGMENT_HASHES;
        let mut held = Vec::new();
        for bytes in segments {
            // Only the print's last segment may be short, or every hash
            // after it would be read as an earlier one.
            if held.len() % MAX_HASHES != 0 {
                return Err(SegmentError::Truncated);
            }
            held.extend(segment::decode(bytes)?);
        }
        // The bytes from the first segment's first hash on, and the print's
        // own first byte before them when the stretch starts there.
        let mut bytes = Vec::with_capacity(held.len() * 4 + 1);
        let mut base = HEAD_BYTES + first * HASH_BYTES;
        if self.start == 0 {
            bytes.push(ALGORITHM_ID);
            base = 0;
        }
        bytes.extend(held.iter().flat_map(|hash| hash.to_be_bytes()));
        let at = |byte: u64| usize::try_from(byte.saturating_sub(base)).unwrap_or(usize::MAX);
        bytes
            .get(at(self.start)..at(end))
            .map(<[u8]>::to_vec)
            .ok_or(SegmentError::Truncated)
    }
}

#[cfg(test)]
// Test code: a failed assertion is the test failing.
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::Print;
    use sha2::{Digest as _, Sha256};

    /// A print of `count` unlike hashes, and its bytes.
    fn print(count: u32) -> (Print, Vec<u8>) {
        let hashes: Vec<u32> = (0..count).map(|i| i.wrapping_mul(2_654_435_761)).collect();
        let mut bytes = vec![ALGORITHM_ID];
        bytes.extend(hashes.iter().flat_map(|hash| hash.to_be_bytes()));
        (Print::from_hashes(hashes), bytes)
    }

    /// The stretch a store that holds `segments` answers.
    fn read(segments: &[Vec<u8>], hashes: u64, offset: u32, most: u32) -> Vec<u8> {
        let window = Window::new(offset, most);
        let (first, count) = window.segments();
        let held: Vec<Vec<u8>> = segments
            .iter()
            .skip(first.try_into().unwrap())
            .take(count.try_into().unwrap())
            .cloned()
            .collect();
        window.cut(hashes, &held).unwrap()
    }

    #[test]
    fn stretches_join_into_the_bytes_the_digest_names() {
        for count in [1, 2_047, 2_048, 2_049, 9_000] {
            let (print, bytes) = print(count);
            let segments = print.segments();
            let size = size(u64::from(count)).unwrap();
            assert_eq!(usize::try_from(size).unwrap(), bytes.len());
            for most in [1_000, 8_191, 8_192, 8_193, 131_072] {
                let mut whole = Vec::new();
                while whole.len() < bytes.len() {
                    let offset = u32::try_from(whole.len()).unwrap();
                    let part = read(&segments, u64::from(count), offset, most);
                    assert!(!part.is_empty() && part.len() <= usize::try_from(most).unwrap());
                    whole.extend(part);
                }
                assert_eq!(whole, bytes, "{count} hashes, {most} at a time");
                assert_eq!(<[u8; 32]>::from(Sha256::digest(&whole)), print.digest());
            }
        }
    }

    #[test]
    fn any_stretch_is_the_same_stretch_of_the_whole() {
        let (print, bytes) = print(5_000);
        let segments = print.segments();
        for offset in [0, 1, 2, 4, 5, 8_190, 8_192, 8_193, 8_194, 20_000, 20_001] {
            for most in [0, 1, 3, 4, 5, 9_000] {
                let start = usize::try_from(offset).unwrap().min(bytes.len());
                let end = (start + most).min(bytes.len());
                assert_eq!(
                    read(&segments, 5_000, offset, u32::try_from(most).unwrap()),
                    bytes[start..end],
                    "{most} bytes from {offset}"
                );
            }
        }
        assert!(read(&segments, 5_000, u32::MAX, 9_000).is_empty());
    }

    #[test]
    fn segments_that_do_not_hold_the_stretch_are_refused() {
        let (print, _) = print(5_000);
        let segments = print.segments();
        let window = Window::new(0, 131_072);
        assert_eq!(
            window.cut(5_000, &segments[..2]),
            Err(SegmentError::Truncated)
        );
        assert_eq!(
            window.cut(5_000, &[segments[2].clone(), segments[0].clone()]),
            Err(SegmentError::Truncated)
        );
        assert_eq!(
            window.cut(5_000, &[vec![9; 9]]),
            Err(SegmentError::Algorithm(9))
        );
        assert_eq!(
            window.cut(u64::MAX, &segments),
            Err(SegmentError::TooManyHashes)
        );
        assert_eq!(size(u64::MAX), None);
    }
}
