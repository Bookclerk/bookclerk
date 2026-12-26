//! Shared oracle for the `fingerprint_segment` fuzz target and the
//! `bookclerk-fingerprint` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one stored fingerprint segment: bytes the database plugin
//! hands back, and later bytes another library or the catalog sends. The
//! invariants, with the Chromaprint library's own compressor as the
//! independent oracle (the decoder is this project's):
//!
//! - decoding never panics and never returns more than
//!   [`segment::MAX_HASHES`] hashes;
//! - an accepted segment is canonical: compressing its hashes gives the
//!   input back byte for byte, so one run of hashes has one stored form;
//! - read as raw hashes, the input compresses to at most
//!   [`segment::MAX_BYTES`] and decodes back to the same hashes;
//! - an input too short to hold one hash compresses to a segment of no
//!   hashes, which the decoder refuses: no stored segment is empty.

use bookclerk_fingerprint::segment;

/// Runs every invariant on one input; panics on a violation.
pub fn check(data: &[u8]) {
    if let Ok(hashes) = segment::decode(data) {
        assert!(hashes.len() <= segment::MAX_HASHES);
        assert_eq!(segment::encode(&hashes), data, "not canonical");
    }
    let hashes: Vec<u32> = data
        .as_chunks::<4>()
        .0
        .iter()
        .take(segment::MAX_HASHES)
        .map(|word| u32::from_be_bytes(*word))
        .collect();
    let encoded = segment::encode(&hashes);
    assert!(encoded.len() <= segment::MAX_BYTES);
    if hashes.is_empty() {
        assert_eq!(
            segment::decode(&encoded),
            Err(segment::SegmentError::TooManyHashes),
            "an empty segment was accepted"
        );
    } else {
        assert_eq!(
            segment::decode(&encoded).as_deref(),
            Ok(hashes.as_slice()),
            "round trip"
        );
    }
}
